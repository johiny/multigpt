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
    ws: Result<Mutex<Workspace>, String>,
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
    fn workspace(&self) -> Result<std::sync::MutexGuard<'_, Workspace>, String> {
        self.ws.as_ref().map_err(Clone::clone)?.lock()
            .map_err(|_| "Internal state lock was poisoned".to_string())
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
fn launch_profile(state: State<'_, AppState>, id: String) -> Result<UiState, String> {
    activate(&state, &id)?;
    build_state(&state)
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
fn import_manager(app: tauri::AppHandle, state: State<'_, AppState>) -> Result<UiState, String> {
    {
        let mut ws = state.workspace()?;
        ws.import_manager_profiles().map_err(|e| e.to_string())?;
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
    let mut ws = state.workspace()?;
    let profile = ws.profile(id).ok_or("Profile not found")?;
    let pids = multigpt_core::process::running_pids(&profile.user_data_dir);
    if !pids.is_empty() {
        desktop::focus_profile(&pids)?;
        return ws.record_switch(id).map_err(|e| e.to_string());
    }
    ws.launch_profile(id, &detection).map_err(|e| e.to_string())?;
    Ok(())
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
            sync::schedule(app.handle().clone());
            if !std::env::args().any(|arg| arg == "--tray") {
                desktop::open(app.handle(), std::env::args().collect());
            }
            Ok(())
        })
        .manage(AppState {
            ws: Workspace::load().map(Mutex::new).map_err(|e| e.to_string()),
            detection: Mutex::new(None),
        })
        .invoke_handler(tauri::generate_handler![
            desktop::desktop_status,
            desktop::set_shortcut,
            limits::read_limits,
            sync::sync_catalog,
            sync::sync_copy,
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
            import_manager,
            save_settings,
            open_path
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
