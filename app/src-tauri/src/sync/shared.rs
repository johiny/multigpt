use super::*;

type Links = HashMap<String, String>;
type History = Vec<(String, String)>;

#[derive(Serialize, Deserialize, PartialEq)]
pub struct Conflict {
    left: String,
    right: String,
    title: String,
    first: History,
    second: History,
}

#[derive(Deserialize)]
pub struct Choice {
    conflict: Conflict,
    prefer_left: bool,
}

pub(super) fn validate(projects: &[Project], peers: &[Project]) -> Result<()> {
    let mut seen = HashSet::new();
    if projects.is_empty() || projects.len() != peers.len() ||
        projects.iter().zip(peers).any(|(first, second)| {
            let paths = roots(first);
            paths.is_empty() || paths.iter().any(String::is_empty) || paths != roots(second)
                || !seen.insert(paths)
        }) {
        return Err("scope".into());
    }
    Ok(())
}

struct Side<'a> {
    server: &'a mut Server,
    dir: PathBuf,
    catalog: Catalog,
    projects: &'a [Project],
    links: Links,
}

impl<'a> Side<'a> {
    fn load(server: &'a mut Server, dir: PathBuf, projects: &'a [Project]) -> Result<Self> {
        let catalog = catalog(server)?;
        for saved in projects {
            let mut matches = catalog.projects.iter().filter(|item| roots(item) == roots(saved));
            let item = matches.next().ok_or("changed")?;
            if matches.next().is_some() || item.id != saved.id || item.name != saved.name {
                return Err("changed".into());
            }
        }
        let links = index(&dir)?;
        Ok(Self { server, dir, catalog, projects, links })
    }

    fn group(&self, thread: &Thread) -> Option<usize> {
        self.projects.iter().position(|project| Some(&project.id) == thread.project.as_ref())
    }

    fn receive(&mut self, group: usize, source: &Thread, turns: &[Value],
        previous: Option<(&Thread, &[Value])>, report: &mut Report) -> Result<()> {
        let incoming = transcript(turns);
        if incoming.is_empty() { report.skipped += 1; return Ok(()); }
        let id = fork(self.server, &self.dir, source, turns)?;
        if transcript(&read_history(self.server, &id)?) != incoming {
            return Err("verification".into());
        }
        let log = self.dir.join("multigpt-copies.json");
        let sequence = latest_copies(&self.links).get(source.id.as_str())
            .map_or(0, |entry| entry.0.saturating_add(1)).max(now_millis());
        self.links.insert(format!("{}:{}:{sequence}", source.id, source.updated), id.clone());
        let tmp = log.with_extension("tmp");
        fs::write(&tmp, serde_json::to_vec(&self.links).map_err(|_| "index")?)
            .and_then(|_| fs::rename(tmp, log)).map_err(|_| "index")?;
        let mut incomplete = !assign_project(self.server, &id, &self.projects[group].id);
        if !incomplete {
            register_sidebar(&self.dir, &self.projects[group], std::slice::from_ref(&id), report);
        }
        if !source.title.is_empty() {
            incomplete |= self.server.call("thread/name/set",
                json!({"threadId":id,"name":source.title})).is_err();
        }
        if let Some((old, before)) = previous {
            let existing = transcript(before);
            report.updated += 1;
            report.added += incoming.len().saturating_sub(existing.len());
            if !incomplete && !existing.is_empty() && portable_only(before)
                && incoming.starts_with(&existing) && incoming.len() > existing.len()
                && self.links.values().any(|linked| linked == &old.id) {
                let unchanged = read_history(self.server, &old.id).is_ok_and(|current|
                    portable_only(&current) && transcript(&current) == existing);
                incomplete = !unchanged || self.server.call("thread/archive",
                    json!({"threadId":old.id})).is_err();
            }
        } else {
            report.copied += 1;
        }
        if incomplete { report.incomplete += 1; }
        Ok(())
    }
}

pub(super) fn execute(rule: &Rule, state: &AppState, choice: Option<&Choice>,
    conflicts: Option<&mut Vec<Conflict>>) -> Result<Report> {
    validate(&rule.projects, &rule.peers)?;
    let (from, to) = rule.paths(state)?;
    let mut src = Server::start(&from)?;
    let mut dst = Server::start(&to)?;
    let mut left = Side::load(&mut src, from, &rule.projects)?;
    let mut right = Side::load(&mut dst, to, &rule.peers)?;
    if rule.paths(state)? != (left.dir.clone(), right.dir.clone()) { return Err("account".into()); }
    reconcile(&mut left, &mut right, choice, conflicts)
}

fn history(turns: &[Value]) -> History {
    transcript(turns).into_iter().map(|(role, text)| (role.into(), text)).collect()
}

fn reconcile(left: &mut Side, right: &mut Side, choice: Option<&Choice>,
    mut conflicts: Option<&mut Vec<Conflict>>) -> Result<Report> {
    let mut report = Report::default();
    let mut edges = Vec::new();
    let mut known = HashSet::new();
    for (links, reverse) in [(&left.links, true), (&right.links, false)] {
        known.extend(links.values().cloned());
        for (origin, (sequence, stamp, copy)) in latest_copies(links) {
            let pair = if reverse { (copy, origin) } else { (origin, copy) };
            edges.push((sequence, stamp, pair.0.to_owned(), pair.1.to_owned()));
        }
    }
    edges.sort_unstable();
    let mut claimed = HashSet::new();
    let pairs = edges.len();
    for (i, (_, _, first, second)) in edges.into_iter().rev().enumerate() {
        progress("compare", i, pairs);
        let fresh_left = claimed.insert(first.clone());
        let fresh_right = claimed.insert(second.clone());
        if !fresh_left || !fresh_right { continue; }
        if choice.is_some_and(|selected| selected.conflict.left != first || selected.conflict.right != second) {
            continue;
        }
        let Some(one) = left.catalog.threads.iter().find(|item| item.id == first).cloned() else { continue };
        let Some(two) = right.catalog.threads.iter().find(|item| item.id == second).cloned() else { continue };
        let Some(group) = left.group(&one) else { continue };
        if right.group(&two) != Some(group) { continue; }
        let histories = read_history(left.server, &first).and_then(|before|
            read_history(right.server, &second).map(|after| (before, after)));
        let (before, after) = match histories {
            Ok(pair) => pair,
            Err(error) if error == "pending" => { report.pending += 1; continue; }
            Err(_) => { report.failed += 1; continue; }
        };
        let change = compare(&transcript(&before), &transcript(&after));
        if choice.is_some() && change != Change::Diverged { return Err("changed".into()); }
        let forward = match change {
            Change::Equal => { report.skipped += 1; continue; }
            Change::Extend(_) => true,
            Change::Ahead => false,
            Change::Diverged => {
                let conflict = Conflict { left:first, right:second, title:one.title.clone(),
                    first:history(&before), second:history(&after) };
                if let Some(list) = conflicts.as_mut() { list.push(conflict); continue; }
                match choice {
                    Some(selected) if selected.conflict == conflict => selected.prefer_left,
                    _ => { report.conflicts += 1; continue; }
                }
            }
        };
        if conflicts.is_some() { continue; }
        if forward {
            right.receive(group, &one, &before, Some((&two, &after)), &mut report)?;
        } else {
            left.receive(group, &two, &after, Some((&one, &before)), &mut report)?;
        }
    }
    if conflicts.is_some() && report.failed + report.pending > 0 {
        return Err("unread".into());
    }
    if choice.is_some() && report.updated == 0 { return Err("changed".into()); }
    if conflicts.is_none() && choice.is_none() {
        let total = left.catalog.threads.len() + right.catalog.threads.len();
        for (i, thread) in left.catalog.threads.iter().enumerate() {
            progress("scan", i, total);
            if let Some(group) = left.group(thread) {
                if !claimed.contains(&thread.id) && !known.contains(&thread.id) {
                    copy_new(left.server, right, thread, group, &mut report)?;
                }
            }
        }
        for (i, thread) in right.catalog.threads.iter().enumerate() {
            progress("scan", left.catalog.threads.len() + i, total);
            if let Some(group) = right.group(thread) {
                if !claimed.contains(&thread.id) && !known.contains(&thread.id) {
                    copy_new(right.server, left, thread, group, &mut report)?;
                }
            }
        }
    }
    Ok(report)
}

fn copy_new(server: &mut Server, target: &mut Side, thread: &Thread, group: usize,
    report: &mut Report) -> Result<()> {
    match read_history(server, &thread.id) {
        Ok(turns) => target.receive(group, thread, &turns, None, report)?,
        Err(error) if error == "pending" => report.pending += 1,
        Err(_) => report.failed += 1,
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_empty_different_and_repeated_workspaces() {
        let project = Project {id:"one".into(),name:"Test".into(),roots:vec!["C:\\demo".into()]};
        let mut peer = project.clone();
        peer.id = "two".into();
        let selected = std::slice::from_ref(&project);
        assert!(validate(selected, std::slice::from_ref(&peer)).is_ok());
        let repeated = vec![project.clone(),project.clone()];
        assert!(validate(&repeated, &repeated).is_err());
        peer.roots.clear();
        assert!(validate(selected, &[peer]).is_err());
        assert!(validate(&[], &[]).is_err());
    }

    fn sample(server: &mut Server, dir: &Path, project: &Project, texts: &[&str]) -> String {
        let thread = Thread {id:String::new(),title:"Demo".into(),project:None,updated:0,cwd:project.roots[0].clone()};
        let turns = texts.iter().map(|text| json!({"items":[
            {"type":"userMessage","content":[{"type":"text","text":text}]},
            {"type":"agentMessage","text":"ok"}
        ]})).collect::<Vec<_>>();
        let id = fork(server, dir, &thread, &turns).unwrap();
        server.call("thread/metadata/update", json!({"threadId":id,"projectId":project.id})).unwrap();
        id
    }

    #[test]
    #[ignore = "requires the Windows Codex CLI"]
    fn cli_shared_roundtrip() {
        let base = std::env::temp_dir().join(format!("shared-{}",Uuid::new_v4()));
        let first = base.join("first");
        let second = base.join("second");
        fs::create_dir_all(&first).unwrap();
        fs::create_dir_all(&second).unwrap();
        let first = first.canonicalize().unwrap();
        let second = second.canonicalize().unwrap();
        let mut src = Server::start(&first).unwrap();
        let mut dst = Server::start(&second).unwrap();
        for server in [&mut src, &mut dst] {
            server.call("project/create",json!({"idempotencyKey":"demo","name":"Demo","roots":[{"path":base}]})).unwrap();
        }
        let projects = catalog(&mut src).unwrap().projects;
        let peers = catalog(&mut dst).unwrap().projects;
        let origin = sample(&mut src,&first,&projects[0],&["hola"]);
        let mut left = Side::load(&mut src, first.clone(), &projects).unwrap();
        let mut right = Side::load(&mut dst, second.clone(), &peers).unwrap();
        assert_eq!(reconcile(&mut left,&mut right,None,None).unwrap().copied,1);
        let original_copy = catalog(&mut dst).unwrap().threads[0].id.clone();
        let extended = sample(&mut dst,&second,&peers[0],&["hola","nuevo"]);
        let mut links = index(&second).unwrap();
        links.insert(format!("{origin}:2:{}",now_millis()+1),extended.clone());
        let log = second.join("multigpt-copies.json");
        fs::write(&log,serde_json::to_vec(&links).unwrap()).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(10));
        let mut left = Side::load(&mut src,first.clone(),&projects).unwrap();
        let mut right = Side::load(&mut dst,second.clone(),&peers).unwrap();
        let report = reconcile(&mut left,&mut right,None,None).unwrap();
        assert_eq!((report.updated,report.copied,report.added),(1,0,2));
        let mut left = Side::load(&mut src,first.clone(),&projects).unwrap();
        let mut right = Side::load(&mut dst,second.clone(),&peers).unwrap();
        let report = reconcile(&mut left,&mut right,None,None).unwrap();
        assert_eq!((report.skipped,report.copied,report.updated),(1,0,0));
        let current = index(&first).unwrap().into_values().next().unwrap();
        let branch = sample(&mut dst,&second,&peers[0],&["hola","diferente"]);
        links.insert(format!("{current}:3:{}",now_millis()),branch);
        fs::write(&log,serde_json::to_vec(&links).unwrap()).unwrap();
        let mut right = Side::load(&mut dst,second.clone(),&peers).unwrap();
        assert_eq!(reconcile(&mut left,&mut right,None,None).unwrap().conflicts,1);
        let mut conflicts = vec![];
        reconcile(&mut left,&mut right,None,Some(&mut conflicts)).unwrap();
        assert_eq!(conflicts.len(),1);
        let mut choice = Choice { conflict:conflicts.pop().unwrap(), prefer_left:true };
        let last = choice.conflict.second.pop().unwrap();
        assert!(reconcile(&mut left,&mut right,Some(&choice),None).is_err());
        choice.conflict.second.push(last);
        assert_eq!(reconcile(&mut left,&mut right,Some(&choice),None).unwrap().updated,1);
        let mut left = Side::load(&mut src,first.clone(),&projects).unwrap();
        let mut right = Side::load(&mut dst,second.clone(),&peers).unwrap();
        let report = reconcile(&mut left,&mut right,None,None).unwrap();
        assert_eq!((report.conflicts,report.copied,report.updated),(0,0,0));
        assert!(right.catalog.threads.iter().any(|thread| thread.id == original_copy));
        drop(src);
        drop(dst);
        for _ in 0..20 {
            if fs::remove_dir_all(&base).is_ok() { return; }
            std::thread::sleep(std::time::Duration::from_millis(150));
        }
        fs::remove_dir_all(base).unwrap();
    }
}
