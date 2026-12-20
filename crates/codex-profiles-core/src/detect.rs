use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

use crate::model::Detection;
use crate::paths;

/// Run a PowerShell snippet without a console window and return stdout.
pub fn powershell(script: &str) -> Option<String> {
    let mut cmd = Command::new("powershell.exe");
    cmd.args([
        "-NoProfile",
        "-NonInteractive",
        "-ExecutionPolicy",
        "Bypass",
        "-Command",
        script,
    ])
    .stdin(std::process::Stdio::null())
    .stderr(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let out = cmd.output().ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if text.is_empty() {
        None
    } else {
        Some(text)
    }
}

/// Resolve a user-supplied path (file, app folder, or package root) to `ChatGPT.exe`.
fn resolve_exe_path(path: &Path) -> Option<PathBuf> {
    let candidates = if path.is_file() {
        vec![path.to_path_buf()]
    } else if path.is_dir() {
        vec![
            path.join("ChatGPT.exe"),
            path.join("app").join("ChatGPT.exe"),
            path.join("app").join("codex.exe"),
        ]
    } else {
        return None;
    };
    candidates.into_iter().find(|p| p.is_file())
}

fn legacy_manager_profiles() -> Vec<Value> {
    let Ok(raw) = std::fs::read_to_string(paths::legacy_manager_profiles_file()) else {
        return Vec::new();
    };
    let Ok(root) = serde_json::from_str::<Value>(&raw) else {
        return Vec::new();
    };
    root.get("profiles")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default()
}

/// Detect the Codex / ChatGPT desktop application.
///
/// Order: explicit override → Microsoft Store / AppX package → executable
/// referenced by an existing Codex Profile Manager profile → common install dirs.
pub fn detect_codex_app(override_path: Option<&str>) -> Detection {
    if let Some(raw) = override_path.map(str::trim).filter(|s| !s.is_empty()) {
        return match resolve_exe_path(Path::new(raw)) {
            Some(exe) => Detection {
                app_path: Some(exe.to_string_lossy().into_owned()),
                origin: "override".into(),
                detail: None,
            },
            None => Detection {
                app_path: None,
                origin: "override".into(),
                detail: Some(format!("Path does not point to a ChatGPT.exe: {raw}")),
            },
        };
    }

    if let Some(exe) = detect_store_app() {
        return Detection {
            app_path: Some(exe.to_string_lossy().into_owned()),
            origin: "store".into(),
            detail: None,
        };
    }

    for profile in legacy_manager_profiles() {
        if let Some(raw) = profile
            .get("paths")
            .and_then(|p| p.get("codexAppPath"))
            .and_then(|v| v.as_str())
        {
            if let Some(exe) = resolve_exe_path(Path::new(raw)) {
                return Detection {
                    app_path: Some(exe.to_string_lossy().into_owned()),
                    origin: "manager".into(),
                    detail: None,
                };
            }
        }
    }

    if let Some(exe) = candidate_paths().into_iter().find(|p| p.is_file()) {
        return Detection {
            app_path: Some(exe.to_string_lossy().into_owned()),
            origin: "candidate".into(),
            detail: None,
        };
    }

    Detection {
        app_path: None,
        origin: "not_found".into(),
        detail: Some(
            "Install the ChatGPT / Codex desktop app from the Microsoft Store, or set its path manually in Settings."
                .into(),
        ),
    }
}

fn detect_store_app() -> Option<PathBuf> {
    let script = "Get-AppxPackage -Name OpenAI.Codex | Sort-Object Version -Descending | Select-Object -First 1 -ExpandProperty InstallLocation";
    let location = powershell(script)?;
    let location = location.trim().trim_matches('"');
    if location.is_empty() {
        return None;
    }
    resolve_exe_path(Path::new(location))
}

fn candidate_paths() -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(local) = dirs::data_local_dir() {
        for base in [
            "Programs/ChatGPT/ChatGPT.exe",
            "Programs/OpenAI/ChatGPT/ChatGPT.exe",
            "Programs/Codex/ChatGPT.exe",
            "Programs/OpenAI Codex/ChatGPT.exe",
        ] {
            out.push(local.join(base));
        }
    }
    for base in [
        r"C:\Program Files\ChatGPT\ChatGPT.exe",
        r"C:\Program Files\OpenAI\ChatGPT\ChatGPT.exe",
        r"C:\Program Files\OpenAI Codex\ChatGPT.exe",
    ] {
        out.push(PathBuf::from(base));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_exe_from_file_and_dir() {
        let dir = std::env::temp_dir().join(format!("cp-detect-{}", std::process::id()));
        let app = dir.join("app");
        std::fs::create_dir_all(&app).unwrap();
        let exe = app.join("ChatGPT.exe");
        std::fs::write(&exe, b"stub").unwrap();
        assert_eq!(resolve_exe_path(&exe).unwrap(), exe);
        assert_eq!(resolve_exe_path(&dir).unwrap(), exe);
        let missing = detect_codex_app(Some(dir.join("missing.exe").to_str().unwrap()));
        assert!(missing.app_path.is_none());
        assert_eq!(missing.origin, "override");
        let found = detect_codex_app(Some(dir.to_str().unwrap()));
        assert_eq!(found.app_path.unwrap(), exe.to_string_lossy());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
