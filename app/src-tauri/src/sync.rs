use crate::{server::Server, AppState};
use multigpt_core::paths::{normalize_for_match, now_rfc3339};
use serde::Serialize;
use serde_json::{json, Value};
use std::{collections::{HashMap, HashSet}, fs, io::Write, path::{Path, PathBuf}};
use uuid::Uuid;

type Result<T> = std::result::Result<T, String>;

#[derive(Serialize)]
pub struct Catalog {
    projects: Vec<Project>,
    threads: Vec<Thread>,
}

#[derive(Serialize)]
struct Project {
    id: String,
    name: String,
    roots: Vec<String>,
}

#[derive(Serialize)]
struct Thread {
    id: String,
    title: String,
    project: Option<String>,
    updated: i64,
    #[serde(skip)]
    cwd: String,
}

fn home(state: &AppState, id: &str) -> Result<PathBuf> {
    let ws = state.workspace()?;
    let dir = Path::new(&ws.profile(id).ok_or("profile")?.codex_home);
    if !dir.is_absolute() { return Err("profile".into()); }
    dir.canonicalize().map_err(|_| "profile".into())
}

fn key(path: &str) -> String {
    normalize_for_match(path).trim_end_matches('\\').to_owned()
}

// Older desktop threads can lack projectId. Prefer the deepest unambiguous
// workspace root, matching path components rather than string prefixes.
fn infer_project(projects: &[Project], cwd: &str) -> Option<String> {
    let cwd = key(cwd);
    let mut matches = projects.iter().filter_map(|p| {
        let depth = p.roots.iter().map(|r| key(r))
            .filter(|root| !root.is_empty() && (cwd == *root ||
                cwd.strip_prefix(root).is_some_and(|tail| tail.starts_with('\\'))))
            .map(|root| root.len()).max()?;
        Some((depth, &p.id))
    }).collect::<Vec<_>>();
    matches.sort_unstable();
    let (depth, id) = matches.pop()?;
    if matches.last().is_some_and(|other| other.0 == depth) { return None; }
    Some(id.clone())
}

fn catalog(server: &mut Server) -> Result<Catalog> {
    let mut projects = Vec::new();
    for p in server.pages("project/list", json!({}))? {
        projects.push(Project {
            id: p["id"].as_str().ok_or("schema")?.into(),
            name: p["name"].as_str().ok_or("schema")?.into(),
            roots: p["roots"].as_array().ok_or("schema")?.iter()
                .filter_map(|r| r["path"].as_str().map(str::to_owned)).collect(),
        });
    }
    let mut threads = Vec::new();
    for v in server.pages("thread/list", json!({"currentAccountOnly":true,"modelProviders":[],"archived":false}))? {
        let cwd = v["cwd"].as_str().unwrap_or_default();
        let project = v["projectId"].as_str().map(str::to_owned)
            .or_else(|| infer_project(&projects, cwd));
        let title = v["name"].as_str().filter(|s| !s.is_empty())
            .or_else(|| v["preview"].as_str()).unwrap_or_default();
        threads.push(Thread {
            id: v["id"].as_str().ok_or("schema")?.into(),
            title: title.lines().next().unwrap_or_default().chars().take(100).collect(),
            project, cwd: cwd.into(), updated: v["updatedAt"].as_i64().ok_or("schema")?,
        });
    }
    Ok(Catalog { projects, threads })
}

#[tauri::command]
pub async fn sync_catalog(state: tauri::State<'_, AppState>, source: String) -> Result<Catalog> {
    let dir = home(&state, &source)?;
    tauri::async_runtime::spawn_blocking(move || catalog(&mut Server::start(&dir)?))
        .await.map_err(|_| "server")?
}

// Only visible text is portable. Never replay tools, instructions or session metadata.
fn messages(turn: &Value) -> Vec<(&'static str, String)> {
    let mut out = Vec::new();
    for item in turn["items"].as_array().into_iter().flatten() {
        match item["type"].as_str() {
            Some("userMessage") => {
                let text = item["content"].as_array().into_iter().flatten()
                    .filter(|part| part["type"] == "text")
                    .filter_map(|part| part["text"].as_str()).collect::<Vec<_>>().join("\n");
                if !text.is_empty() { out.push(("user", text)); }
            }
            Some("agentMessage") => {
                if let Some(text) = item["text"].as_str().filter(|s| !s.is_empty()) {
                    out.push(("assistant", text.into()));
                }
            }
            _ => {}
        }
    }
    out
}

struct Staging(PathBuf);
impl Drop for Staging {
    fn drop(&mut self) { let _ = fs::remove_file(&self.0); }
}

fn fork(dst: &mut Server, dir: &Path, thread: &Thread, turns: &[Value]) -> Result<String> {
    let seed = Uuid::new_v4().to_string();
    let path = dir.join(format!("multigpt-{seed}.jsonl"));
    let mut file = fs::File::create_new(&path).map_err(|_| "write")?;
    let stage = Staging(path);
    let now = now_rfc3339();
    let mut emit = |kind: &str, payload: Value| -> Result<()> {
        let line = json!({"timestamp":now,"type":kind,"payload":payload});
        writeln!(file, "{line}").map_err(|_| "write".into())
    };
    emit("session_meta", json!({"id":seed,"timestamp":now,"cwd":thread.cwd,
        "originator":"multigpt","cli_version":env!("CARGO_PKG_VERSION"),"source":"cli"}))?;
    let mut any = false;
    for turn in turns {
        let items = messages(turn);
        if items.is_empty() { continue; }
        any = true;
        let id = Uuid::new_v4().to_string();
        emit("event_msg", json!({"type":"task_started","turn_id":id}))?;
        for (role, text) in items {
            let (content, event) = if role == "user" { ("input_text","user_message") }
                else { ("output_text","agent_message") };
            emit("response_item", json!({"type":"message","role":role,"content":[{"type":content,"text":text}]}))?;
            emit("event_msg", json!({"type":event,"message":text}))?;
        }
        emit("event_msg", json!({"type":"task_complete","turn_id":id}))?;
    }
    if !any { return Err("empty".into()); }
    drop(file);
    let response = dst.call("thread/fork", json!({"threadId":seed,"path":stage.0,
        "cwd":thread.cwd,"excludeTurns":true}))?;
    response["thread"]["id"].as_str().map(str::to_owned).ok_or("schema".into())
}

#[derive(Default, Serialize)]
pub struct Report {
    created: usize,
    copied: usize,
    skipped: usize,
    failed: usize,
    incomplete: usize,
}

fn roots(p: &Project) -> Vec<String> {
    let mut paths: Vec<_> = p.roots.iter().map(|r| key(r)).collect();
    paths.sort();
    paths
}

fn copy(src: &mut Server, dst: &mut Server, dir: &Path,
        projects: Vec<String>, threads: Vec<String>) -> Result<Report> {
    let source = catalog(src)?;
    let target = catalog(dst)?;
    let mut report = Report::default();
    let mut mapped = HashMap::new();
    let selected: HashSet<_> = threads.iter().collect();
    if projects.is_empty() && selected.is_empty() { return Err("empty".into()); }
    if projects.iter().any(|id| !source.projects.iter().any(|p| p.id == *id))
        || selected.iter().any(|id| !source.threads.iter().any(|t| &t.id == *id)) {
        return Err("changed".into());
    }
    let log = dir.join("multigpt-copies.json");
    let mut copies: HashMap<String,String> = match fs::read(&log) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|_| "index")?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => HashMap::new(),
        Err(_) => return Err("index".into()),
    };
    for p in &source.projects {
        if !projects.contains(&p.id) && !source.threads.iter().any(|t|
            selected.contains(&t.id) && t.project.as_ref() == Some(&p.id)) { continue; }
        let existing = target.projects.iter().find(|q| roots(q) == roots(p)
            && (!p.roots.is_empty() || p.name == q.name));
        let dest = if let Some(q) = existing {
            q.id.clone()
        } else {
            let response = dst.call("project/create", json!({
                "idempotencyKey":format!("multigpt-{}",p.id), "name":p.name,
                "roots":p.roots.iter().map(|path|json!({"path":path})).collect::<Vec<_>>()
            }))?;
            report.created += 1;
            response["project"]["id"].as_str().ok_or("schema")?.to_owned()
        };
        mapped.insert(p.id.clone(), dest);
    }
    for thread in source.threads.iter().filter(|t| selected.contains(&t.id)) {
        let revision = format!("{}:{}", thread.id, thread.updated);
        if thread.id.is_empty() || target.threads.iter().any(|t|
            t.id == thread.id || Some(&t.id) == copies.get(&revision)) {
            report.skipped += 1;
            continue;
        }
        let result = src.pages("thread/turns/list", json!({
            "threadId":thread.id,"sortDirection":"asc","itemsView":"full","limit":25
        })).and_then(|turns| fork(dst, dir, thread, &turns));
        let Ok(id) = result else { report.failed += 1; continue };
        report.copied += 1;
        copies.insert(revision, id.clone());
        let tmp = log.with_extension("tmp");
        fs::write(&tmp, serde_json::to_vec(&copies).map_err(|_| "index")?)
            .and_then(|_| fs::rename(tmp,&log)).map_err(|_| "index")?;
        let mut incomplete = false;
        if !thread.title.is_empty() {
            incomplete |= dst.call("thread/name/set", json!({"threadId":id,"name":thread.title})).is_err();
        }
        if let Some(project) = thread.project.as_ref().and_then(|pid| mapped.get(pid)) {
            incomplete |= dst.call("thread/metadata/update", json!({"threadId":id,"projectId":project})).is_err();
        }
        if incomplete { report.incomplete += 1; }
    }
    Ok(report)
}

#[tauri::command]
pub async fn sync_copy(state: tauri::State<'_, AppState>, source: String, destination: String,
    projects: Vec<String>, threads: Vec<String>) -> Result<Report> {
    let from = home(&state, &source)?;
    let to = home(&state, &destination)?;
    if from == to { return Err("same".into()); }
    tauri::async_runtime::spawn_blocking(move || {
        static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _guard = LOCK.try_lock().map_err(|_| "busy")?;
        copy(&mut Server::start(&from)?, &mut Server::start(&to)?, &to, projects, threads)
    }).await.map_err(|_| "server")?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn infer_only_unambiguous_workspace_paths() {
        let project = |id: &str, path: &str| Project {
            id: id.into(), name: id.into(), roots: vec![path.into()],
        };
        let mut all = vec![project("root", "C:/Dev"), project("app", "C:/Dev/App")];
        assert_eq!(infer_project(&all, "c:/dev/app/src").as_deref(), Some("app"));
        assert_eq!(infer_project(&all, "c:/dev-other"), None);
        all.push(project("other", "C:/Dev/App"));
        assert_eq!(infer_project(&all, "c:/dev/app"), None);
    }

    #[test]
    fn only_conversation_text_is_portable() {
        let turn = json!({"items":[
            {"type":"userMessage","content":[{"type":"text","text":"hola"},{"type":"image","url":"local"}]},
            {"type":"commandExecution","command":"private"},
            {"type":"agentMessage","text":"bien"}
        ]});
        assert_eq!(messages(&turn), vec![("user","hola".into()),("assistant","bien".into())]);
    }

    #[test]
    #[ignore = "requires the Windows Codex CLI"]
    fn cli_roundtrip() {
        let base = std::env::temp_dir().join(format!("multigpt-test-{}",Uuid::new_v4()));
        let a = base.join("a");
        let b = base.join("b");
        fs::create_dir_all(&a).unwrap();
        fs::create_dir_all(&b).unwrap();
        let a = a.canonicalize().unwrap();
        let b = b.canonicalize().unwrap();
        let mut src = Server::start(&a).unwrap();
        let project = src.call("project/create",json!({"idempotencyKey":"test","name":"Demo","roots":[{"path":a}]})).unwrap();
        let sample = Thread { id: String::new(), title:"Demo".into(), cwd:a.display().to_string(), updated:0, project:None };
        let turn = json!({"items":[{"type":"userMessage","content":[{"type":"text","text":"hola"}]},
            {"type":"agentMessage","text":"respuesta"}]});
        let id = fork(&mut src,&a,&sample,&[turn]).unwrap();
        src.call("thread/metadata/update",json!({"threadId":id,"projectId":project["project"]["id"]})).unwrap();
        src.call("thread/name/set",json!({"threadId":id,"name":"Sample"})).unwrap();
        let mut dst = Server::start(&b).unwrap();
        let report = copy(&mut src,&mut dst,&b,vec![],vec![id.clone()]).unwrap();
        assert_eq!((report.created,report.copied,report.failed,report.incomplete),(1,1,0,0));
        drop(dst);
        let mut dst = Server::start(&b).unwrap();
        let result = catalog(&mut dst).unwrap();
        assert_eq!(result.threads.len(),1);
        assert_eq!(result.threads[0].title,"Sample");
        assert_eq!(result.threads[0].project.as_ref(),Some(&result.projects[0].id));
        let turns = dst.pages("thread/turns/list",json!({"threadId":result.threads[0].id,"itemsView":"full"})).unwrap();
        assert_eq!(messages(&turns[0]),vec![("user","hola".into()),("assistant","respuesta".into())]);
        assert_eq!(copy(&mut src,&mut dst,&b,vec![],vec![id]).unwrap().skipped,1);
        drop(src);
        drop(dst);
        // CLI helper processes can briefly retain file handles on Windows.
        for _ in 0..20 {
            if !base.exists() || fs::remove_dir_all(&base).is_ok() { return; }
            std::thread::sleep(std::time::Duration::from_millis(150));
        }
        fs::remove_dir_all(base).unwrap();
    }
}
