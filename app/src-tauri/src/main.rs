#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

use multigpt_core::detect::detect_codex_app;
use multigpt_core::{Detection, ProfileInput, UiState, Workspace};
use serde::Deserialize;
use tauri::State;

mod desktop;
mod limits;
mod server;
mod sync;

struct AppState {
    detection: Mutex<Option<(String, Detection)>>,
}

#[derive(Deserialize, Debug, Clone)]
struct SettingsInput {
    #[serde(default)]
    app_path_override: Option<String>,
}

#[derive(Deserialize, Debug, Clone)]
struct DeleteInput {
    id: String,
    #[serde(default)]
    delete_data: bool,
}

impl AppState {
    fn workspace(&self) -> Result<Workspace, String> {
        Workspace::load().map_err(|error| error.to_string())
    }
}

fn resolve_detection(state: &AppState) -> Result<Detection, String> {
    let override_path = state.workspace()?.settings.app_path_override.clone();
    let key = override_path.clone().unwrap_or_default();
    if let Ok(cache) = state.detection.lock() {
        if let Some((cached_key, detection)) = cache.as_ref() {
            if *cached_key == key {
                return Ok(detection.clone());
            }
        }
    }
    let detection = detect_codex_app(override_path.as_deref());
    if let Ok(mut cache) = state.detection.lock() {
        *cache = Some((key, detection.clone()));
    }
    Ok(detection)
}

fn build_state(state: &AppState) -> Result<UiState, String> {
    let detection = resolve_detection(state)?;
    let ws = state.workspace()?;
    Ok(ws.ui_state(&detection))
}

#[tauri::command]
fn get_state(state: State<'_, AppState>) -> Result<UiState, String> {
    build_state(&state)
}

#[tauri::command]
fn refresh_detection(state: State<'_, AppState>) -> Result<UiState, String> {
    *state
        .detection
        .lock()
        .map_err(|_| "Internal state lock was poisoned".to_string())? = None;
    build_state(&state)
}

#[tauri::command]
fn save_profile(app: tauri::AppHandle, state: State<'_, AppState>, input: ProfileInput) -> Result<UiState, String> {
    {
        let mut ws = state.workspace()?;
        ws.save_profile(input).map_err(|e| e.to_string())?;
    }
    desktop::refresh_menu(&app);
    build_state(&state)
}

#[tauri::command]
fn delete_profile(app: tauri::AppHandle, state: State<'_, AppState>, input: DeleteInput) -> Result<UiState, String> {
    {
        let mut ws = state.workspace()?;
        ws.delete_profile(&input.id, input.delete_data)
            .map_err(|e| e.to_string())?;
    }
    desktop::refresh_menu(&app);
    build_state(&state)
}

#[tauri::command]
async fn launch_profile(app: tauri::AppHandle, id: String) -> Result<UiState, String> {
    use tauri::Manager;
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        activate(&state, &id)?;
        build_state(&state)
    }).await.map_err(|error| error.to_string())?
}

#[tauri::command]
async fn close_profile(state: State<'_, AppState>, id: String) -> Result<bool, String> {
    let ws = state.workspace()?;
    tauri::async_runtime::spawn_blocking(move || ws.exit_from_picker(&id)
        .map(|status| status != multigpt_core::CloseOutcome::StillRunning)
        .map_err(|error| error.to_string())).await.map_err(|error| error.to_string())?
}

#[tauri::command]
fn stop_profile(state: State<'_, AppState>, id: String) -> Result<UiState, String> {
    {
        let mut ws = state.workspace()?;
        ws.stop_profile(&id).map_err(|e| e.to_string())?;
    }
    build_state(&state)
}

#[tauri::command]
fn repair_sandbox(state: State<'_, AppState>, id: String) -> Result<UiState, String> {
    {
        let mut ws = state.workspace()?;
        ws.repair_sandbox(&id).map_err(|e| e.to_string())?;
    }
    build_state(&state)
}

#[tauri::command]
async fn discover_profiles(state: State<'_, AppState>, folder: String) -> Result<Vec<multigpt_core::discovery::Candidate>, String> {
    let known = state.workspace()?.data.profiles.clone();
    tauri::async_runtime::spawn_blocking(move || multigpt_core::discovery::discover(&known, &folder)
        .map_err(|error| error.to_string())).await.map_err(|error| error.to_string())?
}

#[tauri::command]
async fn import_profiles(app: tauri::AppHandle, state: State<'_, AppState>, folder: String,
    selected: Vec<String>) -> Result<UiState, String> {
    let candidates = discover_profiles(state.clone(), folder).await?;
    {
        let mut ws = state.workspace()?;
        ws.import_selected(candidates, selected).map_err(|error| error.to_string())?;
    }
    desktop::refresh_menu(&app);
    build_state(&state)
}

#[tauri::command]
fn save_settings(state: State<'_, AppState>, input: SettingsInput) -> Result<UiState, String> {
    {
        let mut ws = state.workspace()?;
        ws.set_app_path_override(input.app_path_override)
            .map_err(|e| e.to_string())?;
    }
    refresh_detection(state)
}

#[tauri::command]
fn open_path(path: String) -> Result<(), String> {
    let target = PathBuf::from(path.trim());
    if !target.exists() {
        return Err("Path does not exist".into());
    }
    let target = if target.is_file() {
        target
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| target.clone())
    } else {
        target
    };
    Command::new("explorer.exe")
        .arg(&target)
        .spawn()
        .map_err(|e| e.to_string())?;
    Ok(())
}

fn activate(state: &AppState, id: &str) -> Result<(), String> {
    let detection = resolve_detection(state)?;
    state.workspace()?.activate_profile(id, Some(&detection)).map_err(|error| error.to_string())
}

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, args, _| {
            let handle = app.clone();
            let _ = app.run_on_main_thread(move || desktop::open(&handle, args));
        }))
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .plugin(tauri_plugin_autostart::Builder::new().arg("--tray").build())
        .plugin(tauri_plugin_window_state::Builder::default()
            .with_state_flags(tauri_plugin_window_state::StateFlags::SIZE
                | tauri_plugin_window_state::StateFlags::POSITION)
            .build())
        .setup(|app| {
            desktop::setup(app)?;
            #[cfg(windows)]
            multigpt_core::taskbar::watch_profile_windows();
            sync::schedule(app.handle().clone());
            if !std::env::args().any(|arg| arg == "--tray") {
                desktop::open(app.handle(), std::env::args().collect());
            }
            Ok(())
        })
        .manage(AppState {
            detection: Mutex::new(None),
        })
        .invoke_handler(tauri::generate_handler![
            desktop::desktop_status,
            desktop::set_shortcut,
            limits::read_limits,
            sync::sync_catalog,
            sync::sync_copy,
            sync::sync_progress,
            sync::sync_rules,
            sync::sync_enable,
            sync::sync_remove,
            sync::sync_now,
            sync::sync_conflicts,
            get_state,
            refresh_detection,
            save_profile,
            delete_profile,
            launch_profile,
            stop_profile,
            repair_sandbox,
            close_profile,
            discover_profiles,
            import_profiles,
            save_settings,
            open_path
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
