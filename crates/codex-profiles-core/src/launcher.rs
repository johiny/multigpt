use std::path::Path;

use crate::error::Result;

/// Turn a profile name into a safe Windows file name for its `.cmd` launcher.
pub fn launcher_file_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') {
                '_'
            } else {
                c
            }
        })
        .collect();
    let cleaned = cleaned.trim().trim_end_matches('.').to_string();
    let base = if cleaned.is_empty() {
        "profile".to_string()
    } else {
        cleaned
    };
    format!("{base}.cmd")
}

/// Write a launcher that re-opens this profile through the manager executable.
pub fn write_launcher(path: &Path, manager_exe: &Path, profile_id: &str) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let exe = manager_exe.to_string_lossy();
    let content = format!(
        "@echo off\r\nstart \"\" \"{exe}\" --open-profile \"{profile_id}\"\r\n"
    );
    std::fs::write(path, content)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_file_names() {
        assert_eq!(launcher_file_name("Work / Personal: 1?"), "Work _ Personal_ 1_.cmd");
        assert_eq!(launcher_file_name("   "), "profile.cmd");
        assert_eq!(launcher_file_name("mudamuda (puche bussiness)"), "mudamuda (puche bussiness).cmd");
    }
}
