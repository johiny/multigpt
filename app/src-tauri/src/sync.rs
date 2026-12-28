use crate::{server::Server, AppState};
use multigpt_core::paths::{normalize_for_match, now_rfc3339};
use serde::{Deserialize, Serialize};
use tauri::{Emitter, Manager};
use multigpt_core::paths::{data_dir, now_millis};
use std::sync::Mutex;
use serde_json::{json, Value};
use std::{collections::{HashMap, HashSet}, fs, io::Write, path::{Path, PathBuf}};
use uuid::Uuid;

type Result<T> = std::result::Result<T, String>;

mod shared;
mod sidebar;

#[derive(Serialize)]
pub struct Catalog {
    projects: Vec<Project>,
    threads: Vec<Thread>,
}

#[derive(Clone, Deserialize, Serialize)]
pub struct Project {
    id: String,
    name: String,
    roots: Vec<String>,
}

#[derive(Clone, Serialize)]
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

#[derive(Default, Deserialize, Serialize)]
#[serde(default)]
pub struct Report {
    sidebar_updated: usize,
    sidebar_pending: usize,
    updated: usize,
    added: usize,
    ahead: usize,
    conflicts: usize,
    pending: usize,
    created: usize,
    copied: usize,
    skipped: usize,
    failed: usize,
    incomplete: usize,
}

fn register_sidebar(dir: &Path, project: &Project, threads: &[String], report: &mut Report) {
    match sidebar::register(dir, project, threads) {
        Ok(true) => report.sidebar_updated += 1,
        Ok(false) => {}
        Err(_) => report.sidebar_pending += 1,
    }
}

fn assign_project(dst: &mut Server, thread: &str, project: &str) -> bool {
    dst.call("thread/metadata/update", json!({"threadId":thread,"projectId":project}))
        .is_ok_and(|response| response["thread"]["projectId"] == project)
}

fn roots(p: &Project) -> Vec<String> {
    let mut paths: Vec<_> = p.roots.iter().map(|r| key(r)).collect();
    paths.sort();
    paths
}

fn copy(src: &mut Server, dst: &mut Server, dir: &Path,
        projects: Vec<String>, threads: Vec<String>) -> Result<Report> {
    let source = catalog(src)?;
    transfer(source, src, dst, dir, projects, threads, false)
}

fn index(dir: &Path) -> Result<HashMap<String,String>> {
    match fs::read(dir.join("multigpt-copies.json")) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|_| "index".into()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(HashMap::new()),
        Err(_) => Err("index".into()),
    }
}

type Transcript = Vec<(&'static str, String)>;

fn read_history(server: &mut Server, id: &str) -> Result<Vec<Value>> {
    let turns = server.pages("thread/turns/list", json!({
        "threadId":id,"sortDirection":"asc","itemsView":"full","limit":25
    }))?;
    if turns.iter().any(|turn| turn["status"] == "inProgress" || turn["items"].as_array().is_none()
        || turn["itemsView"].as_str().is_some_and(|view| view != "full")) {
        return Err("pending".into());
    }
    Ok(turns)
}

fn transcript(turns: &[Value]) -> Transcript {
    turns.iter().flat_map(messages).collect()
}

#[derive(Debug, PartialEq)]
enum Change {
    Equal,
    Ahead,
    Extend(usize),
    Diverged,
}

fn compare(incoming: &Transcript, existing: &Transcript) -> Change {
    if incoming == existing { Change::Equal }
    else if existing.starts_with(incoming) { Change::Ahead }
    else if incoming.starts_with(existing) { Change::Extend(incoming.len() - existing.len()) }
    else { Change::Diverged }
}

fn latest_copies(copies: &HashMap<String,String>) -> HashMap<&str, (u128, i64, &str)> {
    let mut latest = HashMap::new();
    for (key, id) in copies {
        let Some((origin, revision)) = key.split_once(':') else { continue };
        let (stamp, sequence) = revision.split_once(':').unwrap_or((revision, "0"));
        let (Ok(sequence), Ok(stamp)) = (sequence.parse::<u128>(), stamp.parse::<i64>()) else { continue };
        let entry = latest.entry(origin).or_insert((sequence, stamp, id.as_str()));
        *entry = (*entry).max((sequence, stamp, id.as_str()));
    }
    latest
}

fn portable_only(turns: &[Value]) -> bool {
    turns.iter().all(|turn| turn["items"].as_array().is_some_and(|items| items.iter().all(|item| {
        item["type"] == "agentMessage" || (item["type"] == "userMessage" &&
            item["content"].as_array().is_some_and(|parts| parts.iter().all(|part| part["type"] == "text")))
    })))
}

fn transfer(source: Catalog, src: &mut Server, dst: &mut Server, dir: &Path,
        projects: Vec<String>, threads: Vec<String>, automatic: bool) -> Result<Report> {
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
    let mut copies = index(dir)?;
    let snapshot = copies.clone();
    let latest = latest_copies(&snapshot);
    let active: HashSet<_> = target.threads.iter().map(|item| item.id.as_str()).collect();
    for p in &source.projects {
        if !projects.contains(&p.id) && !source.threads.iter().any(|t|
            selected.contains(&t.id) && t.project.as_ref() == Some(&p.id)) { continue; }
        let existing = target.projects.iter().find(|q| roots(q) == roots(p)
            && (!p.roots.is_empty() || p.name == q.name));
        let dest = if let Some(q) = existing {
            q.clone()
        } else {
            let response = dst.call("project/create", json!({
                "idempotencyKey":format!("multigpt-{}",p.id), "name":p.name,
                "roots":p.roots.iter().map(|path|json!({"path":path})).collect::<Vec<_>>()
            }))?;
            report.created += 1;
            Project {id:response["project"]["id"].as_str().ok_or("schema")?.to_owned(), ..p.clone()}
        };
        mapped.insert(p.id.clone(), (dest, Vec::<String>::new()));
    }
    for (i, thread) in source.threads.iter().filter(|t| selected.contains(&t.id)).enumerate() {
        progress("threads", i, selected.len());
        let revision = format!("{}:{}", thread.id, thread.updated);
        let link = latest.get(thread.id.as_str());
        let previous = link.map(|entry| entry.2).filter(|id| active.contains(id));
        if thread.id.is_empty() || active.contains(thread.id.as_str())
            || (automatic && previous.is_none() && link.is_some_and(|entry| entry.1 == thread.updated)) {
            report.skipped += 1;
            continue;
        }
        let histories = read_history(src, &thread.id).and_then(|turns| {
            let prior = previous.map(|id| read_history(dst, id)).transpose()?;
            Ok((turns, prior))
        });
        let (turns, prior) = match histories {
            Ok(pair) => pair,
            Err(error) if error == "pending" => { report.pending += 1; continue; }
            Err(_) => { report.failed += 1; continue; }
        };
        let incoming = transcript(&turns);
        if incoming.is_empty() { report.skipped += 1; continue; }
        let mut archive = None;
        if let (Some(old), Some(old_id)) = (&prior, previous) {
            let existing = transcript(old);
            match compare(&incoming, &existing) {
                change @ (Change::Equal | Change::Ahead) => {
                    if change == Change::Equal { report.skipped += 1; } else { report.ahead += 1; }
                    // Retry missing desktop links without duplicating the thread.
                    if let Some((project, ids)) = thread.project.as_ref().and_then(|pid| mapped.get_mut(pid)) {
                        let current = target.threads.iter().find(|t| t.id==old_id)
                            .and_then(|t| t.project.as_deref());
                        if current == Some(project.id.as_str())
                            || (!automatic && current.is_none() && assign_project(dst,old_id,&project.id)) {
                            ids.push(old_id.to_owned());
                        } else {
                            report.incomplete += 1;
                        }
                    }
                    continue;
                }
                Change::Diverged => report.conflicts += 1,
                Change::Extend(count) if !existing.is_empty() && portable_only(old) => {
                    archive = Some((old_id, existing, count));
                }
                Change::Extend(_) => report.conflicts += 1,
            }
        }
        let Ok(id) = fork(dst, dir, thread, &turns) else { report.failed += 1; continue };
        if read_history(dst, &id).map(|saved| transcript(&saved)).as_ref() != Ok(&incoming) {
            report.failed += 1;
            continue;
        }
        let sequence = now_millis().max(link.map_or(0, |entry| entry.0.saturating_add(1)));
        copies.insert(format!("{revision}:{sequence}"), id.clone());
        let tmp = log.with_extension("tmp");
        fs::write(&tmp, serde_json::to_vec(&copies).map_err(|_| "index")?)
            .and_then(|_| fs::rename(tmp,&log)).map_err(|_| "index")?;
        let mut incomplete = false;
        if !thread.title.is_empty() {
            incomplete |= dst.call("thread/name/set", json!({"threadId":id,"name":thread.title})).is_err();
        }
        if let Some((project, ids)) = thread.project.as_ref().and_then(|pid| mapped.get_mut(pid)) {
            if assign_project(dst,&id,&project.id) {
                ids.push(id.clone());
            } else {
                incomplete = true;
            }
        }
        if let Some((old_id, existing, count)) = archive {
            let unchanged = read_history(dst, old_id).is_ok_and(|current|
                portable_only(&current) && transcript(&current) == existing);
            if !incomplete && unchanged && dst.call("thread/archive", json!({"threadId":old_id})).is_ok() {
                report.updated += 1;
                report.added += count;
            } else {
                report.copied += 1;
                incomplete = true;
            }
        } else {
            report.copied += 1;
        }
        if incomplete { report.incomplete += 1; }
    }
    progress("finish", selected.len(), selected.len());
    for (project, ids) in mapped.values() {
        register_sidebar(dir, project, ids, &mut report);
    }
    Ok(report)
}

#[tauri::command]
pub async fn sync_copy(app: tauri::AppHandle, state: tauri::State<'_, AppState>, source: String, destination: String,
    projects: Vec<String>, threads: Vec<String>) -> Result<Report> {
    let from = home(&state, &source)?;
    let to = home(&state, &destination)?;
    if from == to { return Err("same".into()); }
    tauri::async_runtime::spawn_blocking(move || {
        let _guard = LOCK.try_lock().map_err(|_| "busy")?;
        let _activity = Activity::start(&app, &source, &destination, None);
        copy(&mut Server::start(&from)?, &mut Server::start(&to)?, &to, projects, threads)
    }).await.map_err(|_| "server")?
}

static LOCK: Mutex<()> = Mutex::new(());

// LOCK serializes transfers. Keep the snapshot readable while a server call blocks.
static ACTIVE: Mutex<Option<Value>> = Mutex::new(None);

#[tauri::command]
pub fn sync_progress() -> Option<Value> {
    ACTIVE.lock().ok()?.clone()
}

struct Activity<'a>(&'a tauri::AppHandle, Option<String>);

impl<'a> Activity<'a> {
    fn start(app: &'a tauri::AppHandle, source: &str, destination: &str, rule: Option<&Rule>) -> Self {
        let id = rule.map(|r| r.id.clone());
        if let Ok(mut active) = ACTIVE.lock() {
            *active = Some(json!({"source":source, "destination":destination, "rule":id,
                "shared":rule.is_some_and(|r| !r.peers.is_empty()), "stage":"prepare"}));
        }
        let _ = app.emit("sync-activity", json!({"running":true,"rule":id}));
        Self(app, id)
    }
}

impl Drop for Activity<'_> {
    fn drop(&mut self) {
        if let Ok(mut active) = ACTIVE.lock() { *active = None; }
        let _ = self.0.emit("sync-activity", json!({"running":false,"rule":self.1}));
    }
}

fn progress(stage: &str, done: usize, total: usize) {
    if let Ok(mut active) = ACTIVE.lock() {
        if let Some(data) = active.as_mut() {
            data["stage"] = json!(stage);
            data["done"] = json!(done);
            data["total"] = json!(total);
        }
    }
}

#[derive(Deserialize, Serialize, PartialEq, Debug)]
pub struct Account {
    user: String,
    account: String,
}

fn account(dir: &Path) -> Result<Account> {
    let identity = multigpt_core::identity::read_identity(dir).ok_or("account")?;
    Ok(Account {
        user: identity.user_id.filter(|value| !value.is_empty()).ok_or("account")?,
        account: identity.account_id.filter(|value| !value.is_empty()).ok_or("account")?,
    })
}

#[derive(Deserialize, Serialize)]
struct Run {
    time: u64,
    result: Result<Report>,
}

#[derive(Deserialize, Serialize)]
struct Rule {
    #[serde(default)]
    peers: Vec<Project>,
    id: String,
    source: String,
    destination: String,
    accounts: [Account; 2],
    projects: Vec<Project>,
    minutes: u64,
    history: Vec<Run>,
}

fn rules() -> Result<Vec<Rule>> {
    match fs::read(data_dir().join("sync-rules.json")) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|_| "rules".into()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(_) => Err("rules".into()),
    }
}

fn save_rules(items: &[Rule]) -> Result<()> {
    let file = data_dir().join("sync-rules.json");
    let tmp = file.with_extension("tmp");
    fs::write(&tmp, serde_json::to_vec_pretty(items).map_err(|_| "rules")?)
        .and_then(|_| fs::rename(tmp, file)).map_err(|_| "rules".into())
}

#[tauri::command]
pub fn sync_rules() -> Result<Value> {
    Ok(Value::Array(rules()?.iter().map(|rule| json!({
        "id":rule.id, "source":rule.source, "destination":rule.destination,
        "projects":rule.projects.iter().map(|project| &project.name).collect::<Vec<_>>(),
        "minutes":rule.minutes, "history":rule.history, "shared":!rule.peers.is_empty()
    })).collect()))
}

#[tauri::command]
pub fn sync_remove(id: String) -> Result<()> {
    let _guard = LOCK.try_lock().map_err(|_| "busy")?;
    let mut items = rules()?;
    items.retain(|rule| rule.id != id);
    save_rules(&items)
}

impl Rule {
    fn paths(&self, state: &AppState) -> Result<(PathBuf, PathBuf)> {
        let from = home(state, &self.source)?;
        let to = home(state, &self.destination)?;
        if from == to { return Err("same".into()); }
        if [account(&from)?, account(&to)?] != self.accounts { return Err("account".into()); }
        Ok((from, to))
    }

    fn due(&self, now: u64) -> bool {
        matches!(self.minutes, 5 | 15 | 60) && self.history.first().map_or(true, |run|
            now.saturating_sub(run.time) >= self.minutes * 60000)
    }

    fn run(&self, state: &AppState, choice: Option<&shared::Choice>) -> Result<Report> {
        if !self.peers.is_empty() {
            return shared::execute(self, state, choice, None);
        }
        if choice.is_some() { return Err("changed".into()); }
        let (from, to) = self.paths(state)?;
        let mut src = Server::start(&from)?;
        let source = catalog(&mut src)?;
        let threads = automatic_threads(&source, &self.projects, index(&from)?)?;
        let mut dst = Server::start(&to)?;
        if self.paths(state)? != (from, to.clone()) { return Err("changed".into()); }
        let projects = self.projects.iter().map(|project| project.id.clone()).collect();
        transfer(source, &mut src, &mut dst, &to, projects, threads, true)
    }
}

fn automatic_threads(source: &Catalog, projects: &[Project], copies: HashMap<String,String>) -> Result<Vec<String>> {
    if projects.is_empty() || projects.iter().any(|saved| !source.projects.iter().any(|current|
        current.id == saved.id && current.name == saved.name && roots(current) == roots(saved))) {
        return Err("changed".into());
    }
    let imported: HashSet<_> = copies.into_values().collect();
    Ok(source.threads.iter().filter(|thread| !imported.contains(&thread.id)
        && projects.iter().any(|project| thread.project.as_ref() == Some(&project.id)))
        .map(|thread| thread.id.clone()).collect())
}

#[tauri::command]
pub fn sync_enable(state: tauri::State<'_, AppState>, source: String, destination: String,
    accounts: [Account; 2], projects: Vec<Project>, minutes: u64, peers: Option<Vec<Project>>) -> Result<String> {
    let _guard = LOCK.try_lock().map_err(|_| "busy")?;
    let mut items = rules()?;
    let rule = Rule { id: Uuid::new_v4().to_string(), source, destination, accounts,
        projects, minutes, history: Vec::new(), peers: peers.unwrap_or_default() };
    if !rule.due(0) || rule.projects.is_empty() { return Err("invalid".into()); }
    rule.paths(&state)?;
    if !rule.peers.is_empty() { shared::validate(&rule.projects, &rule.peers)?; }
    if items.iter().any(|other| {
        let same = other.source == rule.source && other.destination == rule.destination;
        let reverse = other.source == rule.destination && other.destination == rule.source;
        other.projects.iter().any(|old| rule.projects.iter().any(|new|
            (same && old.id == new.id) || (reverse && roots(old) == roots(new))))
    }) {
        return Err("duplicate".into());
    }
    let id = rule.id.clone();
    items.push(rule);
    save_rules(&items)?;
    Ok(id)
}

#[tauri::command]
pub async fn sync_conflicts(app: tauri::AppHandle, id: String) -> Result<Vec<shared::Conflict>> {
    tauri::async_runtime::spawn_blocking(move || {
        let _guard = LOCK.try_lock().map_err(|_| "busy")?;
        let rule = rules()?.into_iter().find(|rule| rule.id == id).ok_or("changed")?;
        let mut conflicts = Vec::new();
        shared::execute(&rule, &app.state::<AppState>(), None, Some(&mut conflicts))?;
        Ok(conflicts)
    }).await.map_err(|_| "server")?
}

#[tauri::command]
pub async fn sync_now(app: tauri::AppHandle, id: String, choice: Option<shared::Choice>) -> Result<()> {
    tauri::async_runtime::spawn_blocking(move || {
        let _guard = LOCK.try_lock().map_err(|_| "busy")?;
        let mut items = rules()?;
        let rule = items.iter_mut().find(|rule| rule.id == id).ok_or("changed")?;
        let _activity = Activity::start(&app, &rule.source, &rule.destination, Some(rule));
        let result = rule.run(&app.state::<AppState>(), choice.as_ref());
        if choice.is_some() && result.is_err() { return result.map(|_| ()); }
        rule.record(result);
        save_rules(&items)
    }).await.map_err(|_| "server")?
}

impl Rule {
    fn record(&mut self, result: Result<Report>) {
        self.history.insert(0, Run { time: now_millis() as u64, result });
        self.history.truncate(20);
    }
}

fn tick(app: &tauri::AppHandle) -> Result<()> {
    let _guard = LOCK.try_lock().map_err(|_| "busy")?;
    let mut items = rules()?;
    let now = now_millis() as u64;
    if let Some(rule) = items.iter_mut().filter(|rule| rule.due(now))
        .min_by_key(|rule| rule.history.first().map_or(0, |run| run.time)) {
        let _activity = Activity::start(app, &rule.source, &rule.destination, Some(rule));
        rule.record(rule.run(&app.state::<AppState>(), None));
        save_rules(&items)?;
    }
    Ok(())
}

pub fn schedule(app: tauri::AppHandle) {
    std::thread::spawn(move || loop {
        std::thread::sleep(std::time::Duration::from_secs(15));
        if let Err(error) = tick(&app) {
            if error != "busy" { eprintln!("Sync: {error}"); }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn existing_rules_keep_their_original_direction() {
        let rule: Rule = serde_json::from_value(json!({
            "id":"example","source":"left","destination":"right",
            "accounts":[{"user":"one","account":"first"},{"user":"two","account":"second"}],
            "projects":[{"id":"project","name":"demo","roots":["C:/demo"]}],
            "minutes":5,"history":[]
        })).unwrap();
        assert!(rule.peers.is_empty());
    }

    #[test]
    fn old_reports_and_revision_links_remain_readable() {
        let report: Report = serde_json::from_value(json!({"copied":2,"skipped":1})).unwrap();
        assert_eq!((report.copied,report.added,report.conflicts),(2,0,0));
        let links = HashMap::from([
            ("origin:99".into(),"old".into()),
            ("origin:99:1000".into(),"first".into()),
            ("origin:99:1001".into(),"next".into()),
            ("other:30".into(),"legacy".into()),
        ]);
        let latest = latest_copies(&links);
        assert_eq!(latest["origin"].2,"next");
        assert_eq!(latest["other"].2,"legacy");
    }

    #[test]
    fn prefix_matching_respects_roles_repetitions_and_branches() {
        let first = vec![("user", "same".into())];
        let repeated = vec![("user", "same".into()), ("user", "same".into())];
        let answer = vec![("user", "same".into()), ("assistant", "same".into())];
        assert_eq!(compare(&first, &first), Change::Equal);
        assert_eq!(compare(&repeated, &first), Change::Extend(1));
        assert_eq!(compare(&first, &answer), Change::Ahead);
        assert_eq!(compare(&answer, &repeated), Change::Diverged);
        assert!(!portable_only(&[json!({"items":[{"type":"commandExecution"}]})]));
    }

    #[test]
    fn automatic_scope_excludes_imports_and_detects_reassigned_projects() {
        let project = Project { id: "demo".into(), name: "Demo".into(), roots: vec!["C:\\demo".into()] };
        let make = |id: &str, group: &str| Thread {
            id: id.into(), title: id.into(), cwd: String::new(), updated: 10, project: Some(group.into())
        };
        let mut source = Catalog {
            projects: vec![project.clone()],
            threads: vec![make("local","demo"), make("import","demo"), make("other","private")]
        };
        let saved = [project];
        let copies = HashMap::from([("original:1".into(),"import".into())]);
        assert_eq!(automatic_threads(&source,&saved,copies).unwrap(), vec!["local"]);
        source.projects[0].roots.clear();
        assert!(automatic_threads(&source,&saved,HashMap::new()).is_err());
    }

    #[test]
    fn first_run_is_queued_then_waits_for_interval() {
        let mut rule = Rule {
            id: "rule".into(), source: "first".into(), destination: "second".into(),
            accounts: ["one","two"].map(|user| Account { user: user.into(), account: "demo".into() }),
            projects: vec![], peers: vec![], minutes: 5, history: vec![],
        };
        assert!(rule.due(0));
        rule.history.push(Run { time: 100, result: Err("account".into()) });
        assert!(!rule.due(300099));
        assert!(rule.due(300100));
        rule.minutes = 0;
        assert!(!rule.due(u64::MAX));
    }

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
        let id = fork(&mut src,&a,&sample,std::slice::from_ref(&turn)).unwrap();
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
        assert_eq!((report.sidebar_updated,report.sidebar_pending),(1,0));
        let sidebar = rusqlite::Connection::open(b.join(".codex-global-state.sqlite")).unwrap();
        let report = copy(&mut src,&mut dst,&b,vec![project["project"]["id"].as_str().unwrap().into()],vec![id]).unwrap();
        assert_eq!((report.skipped,report.copied,report.created,report.sidebar_updated),(1,0,0,0));
        let raw:String = sidebar.query_row("SELECT value FROM settings WHERE key='thread-project-assignments'",[],|row|row.get(0)).unwrap();
        assert!(serde_json::from_str::<Value>(&raw).unwrap()[&result.threads[0].id]["projectId"].is_string());
        drop(sidebar);
        let source = catalog(&mut src).unwrap();
        let selected = automatic_threads(&source, &source.projects, index(&a).unwrap()).unwrap();
        let projects = source.projects.iter().map(|project| project.id.clone()).collect();
        let report = transfer(source, &mut src, &mut dst, &b, projects, selected, true).unwrap();
        assert_eq!((report.copied, report.skipped), (0, 1));
        assert_eq!((report.sidebar_pending, report.sidebar_updated), (0,0));
        assert!(automatic_threads(&result, &result.projects, index(&b).unwrap()).unwrap().is_empty());
        let next = json!({"items":[{"type":"userMessage","content":[{"type":"text","text":"nuevo"}]},
            {"type":"agentMessage","text":"otra respuesta"}]});
        let extended = fork(&mut src, &a, &sample, &[turn.clone(), next.clone()]).unwrap();
        let old = &result.threads[0].id;
        let log = b.join("multigpt-copies.json");
        let legacy = HashMap::from([(format!("{extended}:1"), old.clone())]);
        fs::write(&log, serde_json::to_vec(&legacy).unwrap()).unwrap();
        let report = copy(&mut src, &mut dst, &b, vec![], vec![extended.clone()]).unwrap();
        assert_eq!((report.updated,report.added,report.failed,report.incomplete,report.conflicts),(1,2,0,0,0));
        drop(dst);
        let mut dst = Server::start(&b).unwrap();
        let latest = catalog(&mut dst).unwrap();
        assert_eq!(latest.threads.len(),1);
        let latest_id = &latest.threads[0].id;
        assert_eq!(transcript(&read_history(&mut dst, latest_id).unwrap()),transcript(&[turn.clone(),next]));
        assert_eq!(copy(&mut src,&mut dst,&b,vec![],vec![extended]).unwrap().skipped,1);
        let shorter = fork(&mut src,&a,&sample,&[turn]).unwrap();
        let branch = fork(&mut src,&a,&sample,&[json!({"items":[
            {"type":"userMessage","content":[{"type":"text","text":"hola"}]},
            {"type":"agentMessage","text":"rama"}]})]).unwrap();
        let mut links = index(&b).unwrap();
        for origin in [&shorter, &branch] { links.insert(format!("{origin}:1"),latest_id.clone()); }
        fs::write(log,serde_json::to_vec(&links).unwrap()).unwrap();
        let source = catalog(&mut src).unwrap();
        let report = transfer(source,&mut src,&mut dst,&b,vec![],vec![shorter,branch.clone()],true).unwrap();
        assert_eq!((report.ahead, report.conflicts, report.copied),(1,1,1));
        assert_eq!(copy(&mut src,&mut dst,&b,vec![],vec![branch]).unwrap().skipped,1);
        assert_eq!(catalog(&mut dst).unwrap().threads.len(),2);
        drop(src);
        drop(dst);
        // CLI helper processes can briefly retain file handles on Windows.
        for _ in 0..100 {
            if !base.exists() || fs::remove_dir_all(&base).is_ok() { return; }
            std::thread::sleep(std::time::Duration::from_millis(150));
        }
        fs::remove_dir_all(base).unwrap();
    }
}
