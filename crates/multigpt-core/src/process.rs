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

#[derive(Default)]
pub struct ProcessIndex(std::collections::HashMap<String, Vec<u32>>);

fn directory_key(path: &str) -> String {
    paths::normalize_for_match(path.trim_matches('"')).trim_end_matches('\\').to_owned()
}

impl ProcessIndex {
    pub fn scan() -> Self {
        let mut sys = System::new();
        sys.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing().with_cmd(UpdateKind::OnlyIfNotSet),
        );
        let mut index = Self::default();
        for (pid, process) in sys.processes() {
            index.record(pid.as_u32(), &process.name().to_string_lossy(),
                process.cmd().iter().filter_map(|arg| arg.to_str()));
        }
        index
    }

    fn record<'a>(&mut self, pid: u32, name: &str, mut args: impl Iterator<Item = &'a str>) {
        if !name.eq_ignore_ascii_case("chatgpt.exe") && !name.eq_ignore_ascii_case("codex.exe") {
            return;
        }
        while let Some(arg) = args.next() {
            let dir = if arg == "--user-data-dir" {
                args.next()
            } else {
                arg.strip_prefix("--user-data-dir=")
            };
            if let Some(path) = dir {
                let key = directory_key(path);
                if !key.is_empty() {
                    self.0.entry(key).or_default().push(pid);
                }
                break;
            }
        }
    }

    pub fn pids(&self, dir: &str) -> Vec<u32> {
        let mut ids = self.0.get(&directory_key(dir)).cloned().unwrap_or_default();
        ids.sort_unstable();
        ids
    }
}

pub fn running_pids(dir: &str) -> Vec<u32> {
    ProcessIndex::scan().pids(dir)
}

#[cfg(windows)]
fn store_alias(exe: &Path, local: &Path) -> Option<std::path::PathBuf> {
    // Direct execution inside WindowsApps loses the package identity used by
    // the shell. The package-specific alias still accepts our argv and env.
    let package = exe.parent()?.parent()?;
    let name = package.file_name()?.to_str()?.to_ascii_lowercase();
    if !name.starts_with("openai.codex_") || !name.ends_with("__2p2nqsd0c76g0")
        || !package.parent()?.file_name()?.eq_ignore_ascii_case("WindowsApps")
        || !exe.file_name()?.eq_ignore_ascii_case("ChatGPT.exe")
        || !exe.parent()?.file_name()?.eq_ignore_ascii_case("app")
    {
        return None;
    }
    Some(local.join("Microsoft/WindowsApps/OpenAI.Codex_2p2nqsd0c76g0/chatgpt-desktop.exe"))
}

fn desktop_command(exe: &str) -> Command {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        if let Some(alias) = dirs::data_local_dir().and_then(|local| store_alias(Path::new(exe), &local)) {
            if alias.symlink_metadata().is_ok_and(|m| m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0) {
                return Command::new(alias);
            }
        }
    }
    Command::new(exe)
}

/// Launch the desktop app for a profile with an isolated `CODEX_HOME` and `--user-data-dir`.
pub fn launch(profile: &Profile, exe: &str, api_key: Option<&str>) -> Result<u32> {
    if !Path::new(exe).is_file() {
        return Err(Error::msg(format!("Executable not found: {exe}")));
    }
    std::fs::create_dir_all(&profile.user_data_dir)?;
    std::fs::create_dir_all(&profile.codex_home)?;

    let mut cmd = desktop_command(exe);
    cmd.arg(format!("--user-data-dir={}", profile.user_data_dir))
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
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

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    #[ignore = "requires an installed Store copy of ChatGPT with its alias enabled"]
    fn installed_store_command_uses_alias() {
        let exe = crate::detect::detect_codex_app(None).app_path.unwrap();
        let command = desktop_command(&exe);
        assert_eq!(Path::new(command.get_program()).file_name().unwrap(), "chatgpt-desktop.exe");
    }

    #[cfg(windows)]
    #[test]
    fn alias_only_for_official_store_install() {
        let local = Path::new(r"C:\Local");
        let exe = Path::new(r"C:\Program Files\WindowsApps\OpenAI.Codex_26.1218.14179.0_x64__2p2nqsd0c76g0\app\ChatGPT.exe");
        assert_eq!(store_alias(exe, local).unwrap(), local.join("Microsoft/WindowsApps/OpenAI.Codex_2p2nqsd0c76g0/chatgpt-desktop.exe"));
        assert!(store_alias(Path::new(r"C:\custom\app\ChatGPT.exe"), local).is_none());
        assert!(store_alias(&exe.with_file_name("other.exe"), local).is_none());
    }

    #[test]
    fn only_exact_profile_arguments_match() {
        let mut index = ProcessIndex::default();
        index.record(4, "ChatGPT.exe", [r"--user-data-dir=C:\My Profiles\one"].into_iter());
        index.record(2, "CODEX.EXE", ["--user-data-dir", "c:/my profiles/one/"].into_iter());
        index.record(5, "ChatGPT.exe", ["--user-data-dir=c:/my profiles/one-2"].into_iter());
        index.record(6, "ChatGPT.exe", ["--log=c:/my profiles/one"].into_iter());
        index.record(7, "editor.exe", ["--user-data-dir=c:/my profiles/one"].into_iter());
        assert_eq!(index.pids("C:/My Profiles/ONE"), vec![2, 4]);
        assert!(index.pids("").is_empty());
    }
}
