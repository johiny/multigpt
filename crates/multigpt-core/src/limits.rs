//! Live Codex quota lookup through the installed Windows Codex CLI app-server.
//!
//! Shared by the desktop app (`read_limits`), the CLI (`multigpt-cli usage`) and
//! the MCP server (`get_usage`). Only quota metadata is returned; no tokens or
//! credentials leave the child process.
use crate::model::{AuthMode, Profile};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::mpsc,
    time::Duration,
};

/// Maximum time allowed for one Codex app-server exchange.
const QUERY_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Debug, thiserror::Error, Clone, PartialEq, Eq)]
pub enum LimitsError {
    #[error("Codex CLI is not installed")]
    MissingCli,
    #[error("Profile is not signed in with a ChatGPT account")]
    MissingAuth,
    #[error("Only ChatGPT-account profiles have Codex quota")]
    UnsupportedAccount,
    #[error("Codex did not return usage data")]
    Unavailable,
}

/// One quota window, serialized in camelCase for the desktop app's `read_limits`.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Window {
    pub used_percent: f64,
    pub window_duration_mins: Option<u64>,
    pub resets_at: Option<i64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Limits {
    pub plan: Option<String>,
    pub windows: Vec<Window>,
}

/// One quota window with derived remaining percentage and ISO reset time.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct UsageWindow {
    pub window_duration_mins: Option<u64>,
    pub used_percent: f64,
    pub remaining_percent: f64,
    pub resets_at: Option<i64>,
    pub resets_at_iso: Option<String>,
}

/// Public report shared verbatim by `multigpt-cli usage --json` and MCP `get_usage`.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct UsageReport {
    pub profile_id: String,
    pub name: String,
    pub plan: Option<String>,
    pub checked_at: String,
    pub windows: Vec<UsageWindow>,
}

impl From<Window> for UsageWindow {
    fn from(window: Window) -> Self {
        Self {
            window_duration_mins: window.window_duration_mins,
            used_percent: window.used_percent,
            remaining_percent: remaining_percent(window.used_percent),
            resets_at: window.resets_at,
            resets_at_iso: window.resets_at.and_then(iso_from_epoch),
        }
    }
}

/// Remaining quota clamped to 0–100 so odd upstream values never read negative.
pub fn remaining_percent(used_percent: f64) -> f64 {
    (100.0 - used_percent).clamp(0.0, 100.0)
}

fn iso_from_epoch(seconds: i64) -> Option<String> {
    chrono::DateTime::<chrono::Utc>::from_timestamp(seconds, 0)
        .map(|when| when.to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
}

/// Find the newest installed Codex CLI and start its app-server for `home`.
pub fn spawn_codex(home: &Path) -> Result<Child, LimitsError> {
    let root = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .ok_or(LimitsError::MissingCli)?
        .join("OpenAI/Codex/bin");
    let exe = std::fs::read_dir(root)
        .map_err(|_| LimitsError::MissingCli)?
        .flatten()
        .map(|entry| entry.path().join("codex.exe"))
        .filter(|path| path.is_file())
        .max_by_key(|path| path.metadata().and_then(|m| m.modified()).ok())
        .ok_or(LimitsError::MissingCli)?;
    let mut cmd = Command::new(exe);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    cmd.arg("app-server")
        .current_dir(home)
        .env("CODEX_HOME", home)
        .env_remove("OPENAI_API_KEY")
        .env_remove("CODEX_API_KEY")
        .env_remove("OPENAI_BASE_URL")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| LimitsError::MissingCli)
}

/// Parse an `account/rateLimits/read` result into the Codex bucket's windows.
pub fn parse_limits(result: &Value) -> Result<Limits, LimitsError> {
    let bucket = result
        .pointer("/rateLimitsByLimitId/codex")
        .unwrap_or(&result["rateLimits"]);
    if bucket["limitId"].as_str().is_some_and(|id| id != "codex") {
        return Err(LimitsError::Unavailable);
    }
    let windows: Vec<Window> = ["primary", "secondary"]
        .iter()
        .filter_map(|key| serde_json::from_value::<Window>(bucket[*key].clone()).ok())
        .filter(|window| window.used_percent >= 0.0)
        .collect();
    if windows.is_empty() {
        return Err(LimitsError::Unavailable);
    }
    let plan = bucket["planType"]
        .as_str()
        .or_else(|| result["rateLimits"]["planType"].as_str())
        .map(str::to_owned);
    Ok(Limits { plan, windows })
}

/// Query the Codex app-server for `home` and return its quota windows.
pub fn query(home: &Path) -> Result<Limits, LimitsError> {
    let mut child = spawn_codex(home)?;
    let mut input = child.stdin.take().ok_or(LimitsError::Unavailable)?;
    let output = child.stdout.take().ok_or(LimitsError::Unavailable)?;
    let (tx, rx) = mpsc::sync_channel(1);
    std::thread::spawn(move || {
        let init = json!({"id":1,"method":"initialize","params":{
            "clientInfo":{"name":"multigpt","version":env!("CARGO_PKG_VERSION")}
        }});
        if writeln!(input, "{init}").is_err() {
            return;
        }
        for line in BufReader::new(output).lines().map_while(Result::ok) {
            let Ok(reply) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            match reply["id"].as_u64() {
                Some(1) if reply.get("result").is_some() => {
                    let ready = json!({"method":"initialized"});
                    let read = json!({"id":2,"method":"account/rateLimits/read"});
                    if writeln!(input, "{ready}\n{read}").is_err() {
                        break;
                    }
                }
                Some(2) => {
                    let _ = tx.send(parse_limits(&reply["result"]));
                    break;
                }
                Some(1) => break,
                _ => {}
            }
        }
    });
    let outcome = rx.recv_timeout(QUERY_TIMEOUT);
    let _ = child.kill();
    let _ = child.wait();
    outcome.map_err(|_| LimitsError::Unavailable)?
}

/// Validate a profile and read its live quota report.
pub fn report(profile: &Profile) -> Result<UsageReport, LimitsError> {
    if profile.auth_mode != AuthMode::ChatGptAccount {
        return Err(LimitsError::UnsupportedAccount);
    }
    let home = PathBuf::from(&profile.codex_home);
    if !home.is_absolute() || !home.join("auth.json").is_file() {
        return Err(LimitsError::MissingAuth);
    }
    let limits = query(&home)?;
    Ok(UsageReport {
        profile_id: profile.id.clone(),
        name: profile.name.clone(),
        plan: limits.plan,
        checked_at: crate::paths::now_rfc3339(),
        windows: limits.windows.into_iter().map(UsageWindow::from).collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefers_codex_bucket_and_only_returns_window_metadata() {
        let result = json!({
            "rateLimits": {"primary":{"usedPercent":9}},
            "rateLimitsByLimitId":{"codex":{
                "primary":{"usedPercent":100,"resetsAt":123,"extra":"ignored"},
                "secondary":{"usedPercent":25.5,"windowDurationMins":10080},
                "planType":"team"
            }}
        });
        let limits = parse_limits(&result).unwrap();
        assert_eq!(limits.plan.as_deref(), Some("team"));
        assert_eq!(limits.windows.len(), 2);
        assert_eq!(limits.windows[0].used_percent, 100.0);
        assert_eq!(limits.windows[1].window_duration_mins, Some(10080));
        assert!(!serde_json::to_string(&limits.windows)
            .unwrap()
            .contains("extra"));
    }

    #[test]
    fn rejects_missing_usage_and_supports_single_bucket() {
        assert_eq!(parse_limits(&json!({})), Err(LimitsError::Unavailable));
        assert_eq!(
            parse_limits(&json!({"rateLimits":{"limitId":"other","primary":{"usedPercent":100}}})),
            Err(LimitsError::Unavailable)
        );
        let limits = parse_limits(&json!({"rateLimits":{"primary":{"usedPercent":0}}})).unwrap();
        assert_eq!(limits.windows[0].used_percent, 0.0);
        assert_eq!(limits.plan, None);
    }

    #[test]
    fn app_window_serialization_keeps_camel_case_keys() {
        let window = Window {
            used_percent: 3.0,
            window_duration_mins: Some(300),
            resets_at: Some(1798049010),
        };
        let value = serde_json::to_value(&window).unwrap();
        assert_eq!(value["usedPercent"], 3.0);
        assert_eq!(value["windowDurationMins"], 300);
        assert_eq!(value["resetsAt"], 1798049010);
    }

    #[test]
    fn usage_report_exposes_remaining_percent_and_iso_reset() {
        let window: UsageWindow = Window {
            used_percent: 3.0,
            window_duration_mins: Some(300),
            resets_at: Some(1798049010),
        }
        .into();
        assert_eq!(window.remaining_percent, 97.0);
        assert_eq!(
            window.resets_at_iso.as_deref(),
            Some("2026-12-23T18:03:30Z")
        );
        assert_eq!(remaining_percent(62.0), 38.0);
        assert_eq!(remaining_percent(140.0), 0.0);
        assert_eq!(remaining_percent(-5.0), 100.0);
        let report = UsageReport {
            profile_id: "work".into(),
            name: "Work".into(),
            plan: Some("team".into()),
            checked_at: "2026-12-23T16:30:00Z".into(),
            windows: vec![window],
        };
        let value = serde_json::to_value(&report).unwrap();
        assert_eq!(value["profile_id"], "work");
        assert_eq!(value["windows"][0]["remaining_percent"], 97.0);
        assert_eq!(value["windows"][0]["window_duration_mins"], 300);
        assert_eq!(value["windows"][0]["resets_at_iso"], "2026-12-23T18:03:30Z");
    }

    #[test]
    fn report_rejects_api_key_and_missing_auth_without_spawning() {
        let mut profile: Profile = serde_json::from_value(json!({
            "id":"work", "name":"Work", "auth_mode":"api_key",
            "provider":crate::ProviderConfig::default_chatgpt(),
            "codex_home":"Z:\\multigpt-no-such-home", "user_data_dir":"demo",
            "created_at":"", "updated_at":""
        }))
        .unwrap();
        assert_eq!(report(&profile), Err(LimitsError::UnsupportedAccount));
        profile.auth_mode = AuthMode::ChatGptAccount;
        assert_eq!(report(&profile), Err(LimitsError::MissingAuth));
        profile.codex_home = "relative/codex-home".into();
        assert_eq!(report(&profile), Err(LimitsError::MissingAuth));
    }
}
