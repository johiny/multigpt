//! One short-lived Codex app-server query, scoped to the selected profile.
use multigpt_core::limits::{self, Window};
use std::path::PathBuf;

#[tauri::command]
pub async fn read_limits(
    state: tauri::State<'_, super::AppState>,
    id: String,
) -> Result<Vec<Window>, String> {
    let home = {
        let ws = state.workspace()?;
        let profile = ws.profile(&id).ok_or("unavailable")?;
        let dir = PathBuf::from(&profile.codex_home);
        if profile.auth_mode != multigpt_core::AuthMode::ChatGptAccount
            || !dir.is_absolute()
            || !dir.join("auth.json").is_file()
        {
            return Err("unavailable".into());
        }
        dir
    };
    tauri::async_runtime::spawn_blocking(move || {
        limits::query(&home)
            .map(|limits| limits.windows)
            .map_err(|_| "unavailable".to_string())
    })
    .await
    .map_err(|_| "unavailable")?
}
