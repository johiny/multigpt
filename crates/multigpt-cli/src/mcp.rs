mod codex;

use multigpt_core::limits::LimitsError;
use multigpt_core::{process::ProcessIndex, CloseOutcome, Error, Result, Workspace};
use serde_json::{json, Value};
use std::io::{self, BufRead, Write};

const VERSIONS: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

#[derive(Default)]
struct Session<'a> {
    allowed: Vec<&'a str>,
    initialized: bool,
    threads: codex::Threads,
}

fn tools(enabled: bool) -> Vec<Value> {
    let mut result = vec![json!({
        "name":"list_profiles","description":"List available MultiGPT profile IDs and desktop status.",
        "inputSchema":{"type":"object","properties":{},"additionalProperties":false},
        "annotations":{"readOnlyHint":true,"openWorldHint":false}
    })];
    result.push(json!({
        "name":"get_usage",
        "description":"Read the selected profile's live Codex quota using the installed Codex CLI: plan, used and remaining percent, and reset time per window. Read-only; it does not send messages or consume quota.",
        "inputSchema":{"type":"object","properties":{"profile_id":{"type":"string","minLength":1}},
            "required":["profile_id"],"additionalProperties":false},
        "annotations":{"readOnlyHint":true,"openWorldHint":false}
    }));
    if enabled {
        for (name, description) in [
            ("open_profile","Open or focus this desktop profile."),
            ("close_profile","Close this profile and verify exit. Only use force=true with explicit user permission to discard unsaved work."),
            ("send_message","Send text to Codex using the selected signed-in profile and return its reply. Uses account quota. Only forward user-authorized content. Omit thread_id for a new conversation or reuse one returned for this profile during this MCP session."),
        ] {
            let mut schema = json!({"type":"object","properties":{"profile_id":{"type":"string","minLength":1}},
                "required":["profile_id"],"additionalProperties":false});
            if name == "close_profile" {
                schema["properties"]["force"] = json!({"type":"boolean","default":false,"description":"Immediately terminate matching processes without requesting normal closure. May lose unsaved work."});
            }
            if name == "send_message" {
                schema["properties"]["message"] = json!({"type":"string","minLength":1,"maxLength":32000});
                schema["properties"]["thread_id"] = json!({"type":"string","minLength":1});
                schema["required"] = json!(["profile_id","message"]);
            }
            result.push(json!({"name":name,"description":description,"inputSchema":schema}));
        }
    }
    result
}

impl Session<'_> {
    fn usage(&self, args: &Value) -> std::result::Result<Value, &'static str> {
        let fields = args.as_object().ok_or("Expected an object")?;
        if fields.keys().any(|key| key != "profile_id") {
            return Err("Unexpected argument");
        }
        let id = fields
            .get("profile_id")
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty())
            .ok_or("Missing profile_id")?;
        if !self.allowed.is_empty() && !self.allowed.contains(&id) {
            return Err("Profile not authorized");
        }
        let profile = {
            let workspace = Workspace::load().map_err(|_| "Workspace unavailable")?;
            workspace.profile(id).cloned().ok_or("Unknown profile")?
        }; // Do not hold the shared workspace lock while waiting for Codex.
        let report = multigpt_core::limits::report(&profile).map_err(|error| match error {
            LimitsError::MissingCli => "Codex CLI is not installed",
            LimitsError::MissingAuth => "Profile is not signed in with a ChatGPT account",
            LimitsError::UnsupportedAccount => "Only ChatGPT-account profiles have Codex quota",
            LimitsError::Unavailable => "Codex did not return usage data",
        })?;
        serde_json::to_value(report).map_err(|_| "Codex did not return usage data")
    }

    fn invoke(&mut self, name: &str, args: &Value) -> std::result::Result<Value, &'static str> {
        let fields = args.as_object().ok_or("Expected an object")?;
        if name == "get_usage" {
            return self.usage(args);
        }
        if name == "list_profiles" && fields.is_empty() {
            let profiles = Workspace::load()
                .map_err(|_| "Workspace unavailable")?
                .data
                .profiles;
            let index = ProcessIndex::scan();
            let rows: Vec<_> = profiles
                .iter()
                .filter(|p| self.allowed.is_empty() || self.allowed.contains(&p.id.as_str()))
                .map(|p| {
                    json!({"id":p.id,"name":p.name,"group":p.group,
                    "running":!index.pids(&p.user_data_dir).is_empty()})
                })
                .collect();
            return Ok(json!(rows));
        }
        let id = args["profile_id"].as_str().ok_or("Missing profile_id")?;
        if !self.allowed.contains(&id) {
            return Err("Profile not authorized");
        }
        if fields.keys().any(|k| {
            k != "profile_id"
                && !(name == "close_profile" && k == "force")
                && !(name == "send_message" && matches!(k.as_str(), "message" | "thread_id"))
        }) {
            return Err("Unexpected argument");
        }
        let mut ws = Workspace::load().map_err(|_| "Workspace unavailable")?;
        let profile = ws.profile(id).ok_or("Unknown profile")?;
        match name {
            "open_profile" => {
                ws.activate_profile(id, None)
                    .map_err(|_| "Cannot activate profile")?;
                Ok(json!({"profile_id":id,"activated":true}))
            }
            "close_profile" => {
                let force = match args.get("force") {
                    None => false,
                    Some(Value::Bool(flag)) => *flag,
                    _ => return Err("force must be a boolean"),
                };
                let outcome = ws
                    .close_profile(id, force)
                    .map_err(|_| "Cannot close profile")?;
                close_result(id, force, outcome)
            }
            "send_message" => {
                let profile = profile.clone();
                drop(ws); // Do not hold the shared writer lock while waiting for Codex.
                let message = args["message"]
                    .as_str()
                    .filter(|s| !s.trim().is_empty() && s.chars().count() <= 32000)
                    .ok_or("Invalid message")?;
                let thread = args
                    .get("thread_id")
                    .map(|v| v.as_str().ok_or("Invalid thread_id"))
                    .transpose()?;
                self.threads.send(&profile, message, thread)
            }
            _ => Err("Invalid tool or arguments"),
        }
    }

    fn handle(&mut self, request: Value) -> Option<Value> {
        let id = &request["id"];
        let error = |code, message| json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}});
        if request["jsonrpc"] != "2.0" || !request["method"].is_string() {
            return Some(error(-32600, "Invalid request"));
        }
        request.get("id")?;
        if !id.is_string() && !id.is_i64() {
            return Some(error(-32600, "Invalid id"));
        }
        let params = &request["params"];
        let result = match request["method"].as_str()? {
            "initialize" if !self.initialized => {
                let Some(version) = params["protocolVersion"].as_str() else {
                    return Some(error(-32602, "Missing protocolVersion"));
                };
                self.initialized = true;
                json!({"protocolVersion":if VERSIONS.contains(&version){version}else{VERSIONS[0]},
                    "capabilities":{"tools":{}},"serverInfo":{"name":"multigpt","version":env!("CARGO_PKG_VERSION")}})
            }
            "ping" => json!({}),
            _ if !self.initialized => return Some(error(-32002, "Initialize first")),
            "tools/list" => json!({"tools":tools(!self.allowed.is_empty())}),
            "tools/call" => {
                let Some(name) = params["name"].as_str() else {
                    return Some(error(-32602, "Missing name"));
                };
                if !tools(!self.allowed.is_empty())
                    .iter()
                    .any(|t| t["name"] == name)
                {
                    return Some(error(-32602, "Unknown tool"));
                }
                let (text, failed) =
                    match self.invoke(name, params.get("arguments").unwrap_or(&json!({}))) {
                        Ok(value) => (value.to_string(), false),
                        Err(message) => (message.to_owned(), true),
                    };
                json!({"content":[{"type":"text","text":text}],"isError":failed})
            }
            _ => return Some(error(-32601, "Method not found")),
        };
        Some(json!({"jsonrpc":"2.0","id":id,"result":result}))
    }
}

fn close_result(
    id: &str,
    force: bool,
    outcome: CloseOutcome,
) -> std::result::Result<Value, &'static str> {
    match outcome {
        CloseOutcome::StillRunning if force => Err("Profile still running after forced close. Check the desktop."),
        CloseOutcome::StillRunning => Err("Profile still running. Only retry with force=true after explicit user consent. Unsaved work may be lost."),
        _ => Ok(json!({"profile_id":id,"closed":true,"running":false,
            "already_closed":outcome == CloseOutcome::AlreadyClosed,"forced":outcome == CloseOutcome::Forced})),
    }
}

pub fn serve(mut options: &[&str]) -> Result<()> {
    let mut session = Session::default();
    while let ["--profile", id, rest @ ..] = options {
        if id.trim().is_empty() || id.starts_with("--") {
            break;
        }
        session.allowed.push(*id);
        options = rest;
    }
    if !options.is_empty() {
        return Err(Error::msg("Uso: multigpt-cli mcp [--profile ID]..."));
    }
    let mut output = io::stdout().lock();
    for line in io::stdin().lock().lines() {
        let reply = match serde_json::from_str(&line?) {
            Ok(request) => session.handle(request),
            Err(_) => Some(
                json!({"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":"Parse error"}}),
            ),
        };
        if let Some(reply) = reply {
            writeln!(output, "{reply}")?;
            output.flush()?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn close_reports_exit_or_tool_error() {
        assert!(close_result("work", false, CloseOutcome::StillRunning).is_err());
        assert!(close_result("work", true, CloseOutcome::StillRunning).is_err());
        let result = close_result("work", true, CloseOutcome::Forced).unwrap();
        assert_eq!(result["running"], false);
        assert_eq!(result["forced"], true);
        assert_eq!(
            close_result("work", false, CloseOutcome::AlreadyClosed).unwrap()["already_closed"],
            true
        );
    }

    #[test]
    fn lifecycle_and_permissions() {
        let mut session = Session::default();
        let list = json!({"jsonrpc":"2.0","id":"a","method":"tools/list"});
        assert_eq!(
            session.handle(list.clone()).unwrap()["error"]["code"],
            -32002
        );
        let init = json!({"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2025-06-18"}});
        assert_eq!(
            session.handle(init).unwrap()["result"]["protocolVersion"],
            "2025-06-18"
        );
        assert!(session
            .handle(json!({"jsonrpc":"2.0","method":"notifications/initialized"}))
            .is_none());
        let response = session.handle(list.clone()).unwrap();
        assert_eq!(response["id"], "a");
        assert_eq!(response["result"]["tools"].as_array().unwrap().len(), 2);
        assert_eq!(response["result"]["tools"][1]["name"], "get_usage");
        session.allowed.push("work");
        assert_eq!(
            session.handle(list).unwrap()["result"]["tools"]
                .as_array()
                .unwrap()
                .len(),
            5
        );
        for name in ["open_profile", "close_profile", "send_message", "get_usage"] {
            let request = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":{"profile_id":"personal"}}});
            assert_eq!(session.handle(request).unwrap()["result"]["isError"], true);
            assert!(session
                .invoke(name, &json!({"profile_id":"work","command":"unexpected"}))
                .is_err());
        }
    }

    #[test]
    fn usage_tool_is_read_only_and_validates_arguments() {
        let mut session = Session::default();
        session.handle(json!({"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}));
        session.allowed.push("work");
        let listed = session
            .handle(json!({"jsonrpc":"2.0","id":"t","method":"tools/list"}))
            .unwrap();
        let usage = listed["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|tool| tool["name"] == "get_usage")
            .unwrap()
            .clone();
        assert_eq!(usage["annotations"]["readOnlyHint"], true);
        assert_eq!(usage["inputSchema"]["required"], json!(["profile_id"]));
        assert_eq!(
            session.invoke("get_usage", &json!({})).unwrap_err(),
            "Missing profile_id"
        );
        assert_eq!(
            session
                .invoke("get_usage", &json!({"profile_id":" "}))
                .unwrap_err(),
            "Missing profile_id"
        );
        assert_eq!(
            session
                .invoke("get_usage", &json!({"profile_id":"personal"}))
                .unwrap_err(),
            "Profile not authorized"
        );
        assert_eq!(
            session
                .invoke("get_usage", &json!({"profile_id":"work","extra":true}))
                .unwrap_err(),
            "Unexpected argument"
        );
    }
}
