//! One short-lived Codex app-server query, scoped to the selected profile.
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    io::{BufRead, BufReader, Write},
    path::PathBuf,
    sync::mpsc,
    time::Duration,
};

#[derive(Serialize, Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Window {
    used_percent: f64,
    window_duration_mins: Option<u64>,
    resets_at: Option<i64>,
}

fn windows(result: &Value) -> Result<Vec<Window>, String> {
    let bucket = result.pointer("/rateLimitsByLimitId/codex").unwrap_or(&result["rateLimits"]);
    if bucket["limitId"].as_str().is_some_and(|id| id != "codex") {
        return Err("unavailable".into());
    }
    let windows: Vec<Window> = ["primary", "secondary"].iter()
        .filter_map(|key| serde_json::from_value::<Window>(bucket[*key].clone()).ok())
        .filter(|w| w.used_percent >= 0.0)
        .collect();
    if windows.is_empty() {
        return Err("unavailable".into());
    }
    Ok(windows)
}

fn query(home: PathBuf) -> Result<Vec<Window>, String> {
    let mut child = super::server::spawn(&home)?;
    let mut input = child.stdin.take().unwrap();
    let output = child.stdout.take().unwrap();
    let (tx, rx) = mpsc::sync_channel(1);
    std::thread::spawn(move || {
        let init = json!({"id":1,"method":"initialize","params":{
            "clientInfo":{"name":"multigpt","version":env!("CARGO_PKG_VERSION")}
        }});
        if writeln!(input, "{init}").is_err() { return; }
        for line in BufReader::new(output).lines().map_while(Result::ok) {
            let Ok(reply) = serde_json::from_str::<Value>(&line) else { continue };
            match reply["id"].as_u64() {
                Some(1) if reply.get("result").is_some() => {
                    let ready = json!({"method":"initialized"});
                    let read = json!({"id":2,"method":"account/rateLimits/read"});
                    if writeln!(input, "{ready}\n{read}").is_err() { break; }
                }
                Some(2) => {
                    let _ = tx.send(windows(&reply["result"]));
                    break;
                }
                Some(1) => break,
                _ => {}
            }
        }
    });
    let result = rx.recv_timeout(Duration::from_secs(15));
    let _ = child.kill();
    let _ = child.wait();
    result.map_err(|_| "unavailable")?
}

#[tauri::command]
pub async fn read_limits(state: tauri::State<'_, super::AppState>, id: String) -> Result<Vec<Window>, String> {
    let home = {
        let ws = state.workspace()?;
        let profile = ws.profile(&id).ok_or("unavailable")?;
        let dir = PathBuf::from(&profile.codex_home);
        if profile.auth_mode != multigpt_core::AuthMode::ChatGptAccount
            || !dir.is_absolute() || !dir.join("auth.json").is_file() {
            return Err("unavailable".into());
        }
        dir
    };
    tauri::async_runtime::spawn_blocking(move || query(home))
        .await.map_err(|_| "unavailable")?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefers_codex_and_only_returns_window_metadata() {
        let result = json!({
            "rateLimits": {"primary":{"usedPercent":9}},
            "rateLimitsByLimitId":{"codex":{
                "primary":{"usedPercent":100,"resetsAt":123,"extra":"ignored"},
                "secondary":{"usedPercent":25.5,"windowDurationMins":10080}
            }}
        });
        let data = windows(&result).unwrap();
        assert_eq!(data.len(), 2);
        assert_eq!(data[0].used_percent, 100.0);
        assert_eq!(data[1].window_duration_mins, Some(10080));
        assert!(!serde_json::to_string(&data).unwrap().contains("extra"));
    }

    #[test]
    fn rejects_missing_usage_and_supports_single_bucket() {
        assert!(windows(&json!({})).is_err());
        assert!(windows(&json!({"rateLimits":{"limitId":"other","primary":{"usedPercent":100}}})).is_err());
        let data = windows(&json!({"rateLimits":{"primary":{"usedPercent":0}}})).unwrap();
        assert_eq!(data[0].used_percent, 0.0);
    }
}
