use multigpt_core::{identity, paths, AuthMode, Profile};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    io::{BufRead, BufReader, Write},
    path::PathBuf,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

type Outcome<T> = Result<T, &'static str>;
const FAILURE: &str = "Codex did not return a completed reply. Check login and CLI version before retrying. The message may have been submitted.";

#[derive(PartialEq, Eq)]
struct Owner {
    profile: String,
    home: PathBuf,
    account: Option<String>,
    user: String,
}

#[derive(Default)]
pub(super) struct Threads(HashMap<String, Owner>);

impl Threads {
    fn check(&self, owner: &Owner, thread: Option<&str>) -> Outcome<()> {
        if thread.is_some_and(|id| self.0.get(id) != Some(owner)) {
            return Err("Thread does not belong to this profile and MCP session");
        }
        Ok(())
    }

    pub(super) fn send(
        &mut self,
        profile: &Profile,
        message: &str,
        thread: Option<&str>,
    ) -> Outcome<Value> {
        if profile.auth_mode != AuthMode::ChatGptAccount {
            return Err("Messaging requires a ChatGPT account profile");
        }
        let home = PathBuf::from(&profile.codex_home)
            .canonicalize()
            .map_err(|_| "Profile unavailable")?;
        let identity = identity::read_identity(&home).ok_or("Sign in to this profile first")?;
        let owner = Owner {
            profile: profile.id.clone(),
            home,
            account: identity.account_id,
            user: identity.user_id.unwrap_or(identity.email),
        };
        self.check(&owner, thread)?;
        let root = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| paths::home_dir().join("AppData/Local"))
            .join("OpenAI/Codex/bin");
        let exe = std::fs::read_dir(root)
            .map_err(|_| "Install Codex Desktop CLI first")?
            .flatten()
            .map(|entry| entry.path().join("codex.exe"))
            .filter(|p| p.is_file())
            .max_by_key(|p| p.metadata().and_then(|m| m.modified()).ok())
            .ok_or("Install Codex Desktop CLI first")?;
        let work = paths::data_dir()
            .join("mcp")
            .join(paths::slugify(&profile.id));
        std::fs::create_dir_all(&work).map_err(|_| "Cannot prepare working directory")?;
        let mut cmd = Command::new(exe);
        cmd.current_dir(work).env("CODEX_HOME", &owner.home);
        for (key, _) in std::env::vars_os() {
            let name = key.to_string_lossy().to_ascii_uppercase();
            if name.starts_with("OPENAI_")
                || name.starts_with("CHATGPT_")
                || (name.starts_with("CODEX_") && name != "CODEX_HOME")
            {
                cmd.env_remove(key);
            }
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000);
        }
        cmd.args([
            "exec",
            "--sandbox",
            "read-only",
            "--ignore-user-config",
            "--ignore-rules",
            "--disable",
            "shell_tool",
            "--disable",
            "hooks",
            "--disable",
            "apps",
            "--disable",
            "multi_agent",
            "--json",
            "--skip-git-repo-check",
        ]);
        if let Some(id) = thread {
            cmd.args(["resume", id]);
        }
        cmd.arg("-");
        let (id, reply) = run(cmd, message)?;
        if thread.is_some_and(|previous| previous != id) {
            return Err(FAILURE);
        }
        self.0.insert(id.clone(), owner);
        Ok(json!({"profile_id":profile.id,"thread_id":id,"reply":reply}))
    }
}

fn run(mut cmd: Command, message: &str) -> Outcome<(String, String)> {
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "Cannot start Codex")?;
    let mut input = child.stdin.take().unwrap();
    let output = child.stdout.take().unwrap();
    let text = message.to_owned();
    let writer = thread::spawn(move || input.write_all(text.as_bytes()));
    let reader = thread::spawn(move || parse(BufReader::new(output)));
    let deadline = Instant::now() + Duration::from_secs(120);
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => {
                writer.join().map_err(|_| FAILURE)?.map_err(|_| FAILURE)?;
                return reader.join().map_err(|_| FAILURE)?;
            }
            Ok(Some(_)) => return Err(FAILURE),
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(50)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(FAILURE);
            }
        }
    }
}

fn parse(events: impl BufRead) -> Outcome<(String, String)> {
    let mut id = None;
    let mut answer = None;
    let mut done = false;
    for line in events.lines() {
        let event: Value =
            serde_json::from_str(&line.map_err(|_| FAILURE)?).map_err(|_| FAILURE)?;
        match event["type"].as_str() {
            Some("thread.started") => {
                id = event["thread_id"]
                    .as_str()
                    .filter(|s| {
                        s.len() == 36
                            && s.bytes().enumerate().all(|(i, b)| {
                                if matches!(i, 8 | 13 | 18 | 23) {
                                    b == b'-'
                                } else {
                                    b.is_ascii_hexdigit()
                                }
                            })
                    })
                    .map(str::to_owned)
            }
            Some("item.completed") if event["item"]["type"] == "agent_message" => {
                answer = event["item"]["text"].as_str().map(str::to_owned)
            }
            Some("turn.completed") => done = true,
            Some("turn.failed") => return Err(FAILURE),
            _ => {}
        }
    }
    if !done {
        return Err(FAILURE);
    }
    Ok((id.ok_or(FAILURE)?, answer.ok_or(FAILURE)?))
}

#[cfg(test)]
mod tests {
    use super::*;
    const ID: &str = "00000000-0000-0000-0000-000000000001";

    #[test]
    fn only_final_completed_message_is_returned() {
        let stream = [
            json!({"type":"thread.started","thread_id":ID}),
            json!({"type":"item.completed","item":{"type":"agent_message","text":"preliminary"}}),
            json!({"type":"item.completed","item":{"type":"agent_message","text":"respuesta"}}),
            json!({"type":"item.completed","item":{"type":"command_execution","text":"private"}}),
        ]
        .map(|v| v.to_string())
        .join("\n");
        assert!(parse(stream.as_bytes()).is_err());
        let done = format!("{stream}\n{}", json!({"type":"turn.completed"}));
        assert_eq!(
            parse(done.as_bytes()).unwrap(),
            (ID.into(), "respuesta".into())
        );
        assert!(parse(done.replace(ID, "--last").as_bytes()).is_err());
        assert!(parse(done.replace("turn.completed", "turn.failed").as_bytes()).is_err());
    }

    #[test]
    fn resume_is_scoped_to_session_profile_and_account() {
        let owner = |profile: &str, user: &str| Owner {
            profile: profile.into(),
            home: "test".into(),
            account: None,
            user: user.into(),
        };
        let mut threads = Threads::default();
        assert!(threads.check(&owner("a", "one"), Some(ID)).is_err());
        threads.0.insert(ID.into(), owner("a", "one"));
        assert!(threads.check(&owner("a", "one"), Some(ID)).is_ok());
        assert!(threads.check(&owner("b", "one"), Some(ID)).is_err());
        assert!(threads.check(&owner("a", "two"), Some(ID)).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn mock_child_receives_literal_multiline_input() {
        let mut cmd = Command::new("powershell.exe");
        cmd.args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            r#"
            $text = [Console]::In.ReadToEnd()
            if ($text -cne "--last`n`$x & 'test'") {exit 1}
            '{"type":"thread.started","thread_id":"00000000-0000-0000-0000-000000000001"}'
            '{"type":"item.completed","item":{"type":"agent_message","text":"ok"}}'
            '{"type":"turn.completed"}'
        "#,
        ]);
        assert_eq!(
            run(cmd, "--last\n$x & 'test'").unwrap(),
            (ID.into(), "ok".into())
        );
    }
}
