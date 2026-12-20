#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

use codex_profiles_core::detect::detect_codex_app;
use codex_profiles_core::{Detection, ProfileInput, UiState, Workspace};
use serde::Deserialize;
use tauri::State;

struct AppState {
    ws: Mutex<Workspace>,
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

fn resolve_detection(state: &AppState) -> Detection {
    let override_path = state
        .ws
        .lock()
        .map(|ws| ws.settings.app_path_override.clone())
        .unwrap_or(None);
    let key = override_path.clone().unwrap_or_default();
    if let Ok(cache) = state.detection.lock() {
        if let Some((cached_key, detection)) = cache.as_ref() {
            if *cached_key == key {
                return detection.clone();
            }
        }
    }
    let detection = detect_codex_app(override_path.as_deref());
    if let Ok(mut cache) = state.detection.lock() {
        *cache = Some((key, detection.clone()));
    }
    detection
}

fn build_state(state: &AppState) -> Result<UiState, String> {
    let detection = resolve_detection(state);
    let ws = state
        .ws
        .lock()
        .map_err(|_| "Internal state lock was poisoned".to_string())?;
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
fn save_profile(state: State<'_, AppState>, input: ProfileInput) -> Result<UiState, String> {
    {
        let mut ws = state
            .ws
            .lock()
            .map_err(|_| "Internal state lock was poisoned".to_string())?;
        ws.save_profile(input).map_err(|e| e.to_string())?;
    }
    build_state(&state)
}

#[tauri::command]
fn delete_profile(state: State<'_, AppState>, input: DeleteInput) -> Result<UiState, String> {
    {
        let mut ws = state
            .ws
            .lock()
            .map_err(|_| "Internal state lock was poisoned".to_string())?;
        ws.delete_profile(&input.id, input.delete_data)
            .map_err(|e| e.to_string())?;
    }
    build_state(&state)
}

#[tauri::command]
fn launch_profile(state: State<'_, AppState>, id: String) -> Result<UiState, String> {
    let detection = resolve_detection(&state);
    {
        let mut ws = state
            .ws
            .lock()
            .map_err(|_| "Internal state lock was poisoned".to_string())?;
        ws.launch_profile(&id, &detection).map_err(|e| e.to_string())?;
    }
    build_state(&state)
}

#[tauri::command]
fn stop_profile(state: State<'_, AppState>, id: String) -> Result<UiState, String> {
    {
        let mut ws = state
            .ws
            .lock()
            .map_err(|_| "Internal state lock was poisoned".to_string())?;
        ws.stop_profile(&id).map_err(|e| e.to_string())?;
    }
    build_state(&state)
}

#[tauri::command]
fn repair_sandbox(state: State<'_, AppState>, id: String) -> Result<UiState, String> {
    {
        let mut ws = state
            .ws
            .lock()
            .map_err(|_| "Internal state lock was poisoned".to_string())?;
        ws.repair_sandbox(&id).map_err(|e| e.to_string())?;
    }
    build_state(&state)
}

#[tauri::command]
fn import_manager(state: State<'_, AppState>) -> Result<UiState, String> {
    {
        let mut ws = state
            .ws
            .lock()
            .map_err(|_| "Internal state lock was poisoned".to_string())?;
        ws.import_manager_profiles().map_err(|e| e.to_string())?;
    }
    build_state(&state)
}

#[tauri::command]
fn save_settings(state: State<'_, AppState>, input: SettingsInput) -> Result<UiState, String> {
    {
        let mut ws = state
            .ws
            .lock()
            .map_err(|_| "Internal state lock was poisoned".to_string())?;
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

/// Launcher shortcut entry point: `codex-profiles --open-profile <id>`.
fn handle_cli() -> Option<i32> {
    let args: Vec<String> = std::env::args().collect();
    let index = args.iter().position(|arg| arg == "--open-profile")?;
    let Some(id) = args.get(index + 1) else {
        eprintln!("codex-profiles: missing profile id after --open-profile");
        return Some(2);
    };
    let mut ws = Workspace::load();
    let detection = detect_codex_app(ws.settings.app_path_override.as_deref());
    match ws.launch_profile(id, &detection) {
        Ok(_) => Some(0),
        Err(err) => {
            eprintln!("codex-profiles: {err}");
            Some(1)
        }
    }
}

fn main() {
    if let Some(code) = handle_cli() {
        std::process::exit(code);
    }

    tauri::Builder::default()
        .manage(AppState {
            ws: Mutex::new(Workspace::load()),
            detection: Mutex::new(None),
        })
        .invoke_handler(tauri::generate_handler![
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
