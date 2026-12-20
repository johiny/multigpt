use std::path::{Path, PathBuf};

/// Application data store (profiles.json, settings.json, secrets.dat).
pub fn data_dir() -> PathBuf {
    dirs::data_dir()
        .unwrap_or_else(|| home_dir().join("AppData").join("Roaming"))
        .join("codex-profiles")
}

pub fn home_dir() -> PathBuf {
    dirs::home_dir().unwrap_or_else(|| PathBuf::from("."))
}

/// The stock Codex / ChatGPT app data directory (`~/.codex`).
pub fn default_codex_home() -> PathBuf {
    home_dir().join(".codex")
}

/// Root directory for isolated `CODEX_HOME` directories.
pub fn codex_profiles_root() -> PathBuf {
    home_dir().join(".codex-profiles")
}

/// Root directory for isolated Electron `--user-data-dir` directories.
pub fn user_data_root() -> PathBuf {
    dirs::data_dir()
        .unwrap_or_else(|| home_dir().join("AppData").join("Roaming"))
        .join("Codex Profiles")
}

pub fn desktop_dir() -> PathBuf {
    dirs::desktop_dir().unwrap_or_else(|| home_dir().join("Desktop"))
}

pub fn launcher_dir() -> PathBuf {
    desktop_dir().join("Codex Profiles")
}

/// The Codex Profile Manager (Electron) store, used for one-click import.
pub fn legacy_manager_dir() -> PathBuf {
    dirs::data_dir()
        .unwrap_or_else(|| home_dir().join("AppData").join("Roaming"))
        .join("codex-profile-manager")
}

pub fn legacy_manager_profiles_file() -> PathBuf {
    legacy_manager_dir().join("profiles.json")
}

/// Lowercase ASCII slug suitable for ids and provider keys.
pub fn slugify(input: &str) -> String {
    let mut out = String::new();
    let mut last_dash = false;
    for ch in input.chars().flat_map(|c| c.to_lowercase()) {
        if ch.is_ascii_alphanumeric() {
            out.push(ch);
            last_dash = false;
        } else if !out.is_empty() && !last_dash {
            out.push('-');
            last_dash = true;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    out
}

/// Make `candidate` unique given the currently used ids.
pub fn unique_id(base: &str, used: &[String]) -> String {
    let base = if base.is_empty() { "profile" } else { base };
    if !used.iter().any(|u| u == base) {
        return base.to_string();
    }
    for n in 2..10_000 {
        let candidate = format!("{base}-{n}");
        if !used.iter().any(|u| u == &candidate) {
            return candidate;
        }
    }
    format!("{base}-{}", now_millis())
}

pub fn now_rfc3339() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

pub fn now_millis() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

/// Normalize a path string for command-line comparisons.
pub fn normalize_for_match(input: &str) -> String {
    input
        .replace('/', "\\")
        .trim_start_matches(r"\\?\")
        .to_ascii_lowercase()
}

/// Path to an existing file (or to the given path when missing) for display.
pub fn path_exists(path: &str) -> bool {
    !path.trim().is_empty() && Path::new(path).exists()
}

/// Ensure a directory exists.
pub fn ensure_dir(path: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(path)
}

/// Return `true` when `child` is located inside `parent` (both canonicalized when possible).
pub fn is_within(child: &Path, parent: &Path) -> bool {
    let child = std::fs::canonicalize(child).unwrap_or_else(|_| child.to_path_buf());
    let parent = std::fs::canonicalize(parent).unwrap_or_else(|_| parent.to_path_buf());
    child.starts_with(parent)
}
