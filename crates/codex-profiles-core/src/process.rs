use std::path::Path;
use std::process::Command;

use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

use crate::error::{Error, Result};
use crate::model::{AuthMode, Profile};
use crate::paths;

fn hidden_command(program: &str, args: &[&str]) -> Command {
    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    cmd
}

/// Find running processes whose command line contains the profile's user-data directory.
pub fn running_pids(user_data_dir: &str) -> Vec<u32> {
    let needle = paths::normalize_for_match(user_data_dir);
    if needle.is_empty() {
        return Vec::new();
    }
    let mut sys = System::new();
    // `refresh_processes` does not load command lines; request them explicitly.
    sys.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::nothing().with_cmd(UpdateKind::OnlyIfNotSet),
    );
    let mut pids: Vec<u32> = sys
        .processes()
        .iter()
        .filter_map(|(pid, process)| {
            let joined = process
                .cmd()
                .iter()
                .map(|s| s.to_string_lossy())
                .collect::<Vec<_>>()
                .join(" ");
            if paths::normalize_for_match(&joined).contains(&needle) {
                Some(pid.as_u32())
            } else {
                None
            }
        })
        .collect();
    pids.sort_unstable();
    pids
}

/// Launch the desktop app for a profile with an isolated `CODEX_HOME` and `--user-data-dir`.
pub fn launch(profile: &Profile, exe: &str, api_key: Option<&str>) -> Result<u32> {
    if !Path::new(exe).is_file() {
        return Err(Error::msg(format!("Executable not found: {exe}")));
    }
    std::fs::create_dir_all(&profile.user_data_dir)?;
    std::fs::create_dir_all(&profile.codex_home)?;

    let mut cmd = Command::new(exe);
    cmd.arg(format!("--user-data-dir={}", profile.user_data_dir))
        .env("CODEX_HOME", &profile.codex_home)
        .env_remove("OPENAI_BASE_URL");

    match profile.auth_mode {
        AuthMode::ChatGptAccount => {
            cmd.env_remove("OPENAI_API_KEY");
            cmd.env_remove(&profile.provider.effective_env_key());
        }
        AuthMode::ApiKey => {
            let env_key = profile.provider.effective_env_key();
            match api_key.filter(|k| !k.is_empty()) {
                Some(key) => {
                    cmd.env(&env_key, key);
                }
                None => {
                    return Err(Error::msg(
                        "This profile uses an API key, but no key is stored. Edit the profile and add one.",
                    ))
                }
            }
            if env_key != "OPENAI_API_KEY" {
                cmd.env_remove("OPENAI_API_KEY");
            }
        }
    }

    let child = cmd
        .spawn()
        .map_err(|e| Error::msg(format!("Could not start {exe}: {e}")))?;
    let pid = child.id();
    // The child keeps running independently; dropping `Child` does not terminate it.
    drop(child);
    Ok(pid)
}

/// Terminate the process trees for the given PIDs.
pub fn stop(pids: &[u32]) -> u32 {
    let mut stopped = 0;
    for pid in pids {
        let pid_s = pid.to_string();
        let status = hidden_command("taskkill", &["/PID", &pid_s, "/T", "/F"]).status();
        if status.map(|s| s.success()).unwrap_or(false) {
            stopped += 1;
        }
    }
    stopped
}
