use std::path::{Path, PathBuf};

/// Application data store (profiles.json, settings.json, secrets.dat).
pub fn data_dir() -> PathBuf {
    dirs::data_dir()
        .unwrap_or_else(|| home_dir().join("AppData").join("Roaming"))
        .join("multigpt")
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
    desktop_dir().join("MultiGPT")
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
    if !used.iter().any(|u| u.eq_ignore_ascii_case(base)) {
        return base.to_string();
    }
    for n in 2..10_000 {
        let candidate = format!("{base}-{n}");
        if !used.iter().any(|u| u.eq_ignore_ascii_case(&candidate)) {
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

/// Require the exact profile layout, including after resolving junctions.
pub fn managed_dir(dir: &Path, root: &Path, id: &str, leaf: &str) -> bool {
    if !matches!(Path::new(id).components().collect::<Vec<_>>().as_slice(),
        [std::path::Component::Normal(name)] if *name == std::ffi::OsStr::new(id)) {
        return false;
    }
    dir == root.join(id).join(leaf)
        && matches!((dir.canonicalize(), root.canonicalize()),
            (Ok(actual), Ok(base)) if actual == base.join(id).join(leaf))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_exact_managed_children_can_be_removed() {
        let root = std::env::temp_dir().join(format!("multigpt-layout-{}", std::process::id()));
        let dir = root.join("a").join("user-data");
        std::fs::create_dir_all(&dir).unwrap();
        assert!(managed_dir(&dir, &root, "a", "user-data"));
        assert!(!managed_dir(&root, &root, "a", "user-data"));
        assert!(!managed_dir(&dir, &root, "b", "user-data"));
        assert!(!managed_dir(&dir, &root, "../a", "user-data"));
        std::fs::remove_dir(&dir).unwrap();
        std::fs::remove_dir(dir.parent().unwrap()).unwrap();
        std::fs::remove_dir(root).unwrap();
    }
}
