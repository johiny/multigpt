//! The desktop sidebar uses local IDs, distinct from app-server project IDs.
//! Initialize the desktop settings store only for profiles without prior state.
use super::{key, now_millis, roots, Project};
use rusqlite::{params, Connection, OpenFlags, OptionalExtension, TransactionBehavior};
use serde_json::{json, Value};
use std::{fs, path::Path, time::Duration};
use uuid::Uuid;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const GLOBAL: &str = "global";
const STORE: &str = ".codex-global-state.sqlite";
const SCHEMA: &str = "CREATE TABLE settings(scope TEXT NOT NULL, key TEXT NOT NULL,
    value TEXT NOT NULL, PRIMARY KEY(scope,key)) WITHOUT ROWID;
    PRAGMA user_version = 1;";
const MAPPING: &str = "app-server-project-id-by-legacy-project-id-by-host";
const ORDER: &str = "unified-sidebar-project-order-v1";

fn load(db: &Connection, name: &str, default: Value) -> Result<Value> {
    let raw: Option<String> = db
        .query_row(
            "SELECT value FROM settings WHERE scope='global' AND key=?1",
            [name],
            |r| r.get(0),
        )
        .optional()?;
    let Some(raw) = raw else { return Ok(default) };
    let value: Value = serde_json::from_str(&raw)?;
    if value.is_object() != default.is_object() || value.is_array() != default.is_array() {
        return Err("unexpected sidebar format".into());
    }
    Ok(value)
}

fn save(db: &Connection, scope: &str, name: &str, value: &Value) -> Result<()> {
    db.execute(
        "INSERT INTO settings(scope,key,value) VALUES (?1,?2,?3)
        ON CONFLICT(scope,key) DO UPDATE SET value=excluded.value",
        params![scope, name, serde_json::to_string(value)?],
    )?;
    Ok(())
}

pub(super) fn register(dir: &Path, project: &Project, threads: &[String]) -> Result<bool> {
    let path = dir.join(STORE);
    if !path.try_exists()? {
        // Let Codex migrate legacy settings and recover interrupted writes itself.
        for suffix in [
            "json",
            "json.bak",
            "sqlite-wal",
            "sqlite-shm",
            "sqlite-journal",
        ] {
            if dir
                .join(format!(".codex-global-state.{suffix}"))
                .try_exists()?
            {
                return Err("existing desktop state needs migration or recovery".into());
            }
        }
        // Publish a complete database without replacing one created concurrently.
        let tmp = dir.join(format!(".multigpt-sidebar-{}.sqlite", Uuid::new_v4()));
        let result = (|| -> Result<()> {
            let mut db = Connection::open(&tmp)?;
            let tx = db.transaction()?;
            tx.execute_batch(SCHEMA)?;
            update(&tx, dir, project, threads)?;
            tx.commit()?;
            db.close().map_err(|(_, err)| err)?;
            Ok(())
        })();
        let published = result.and_then(|_| Ok(fs::hard_link(&tmp, &path)?));
        let _ = fs::remove_file(&tmp);
        match published {
            Ok(()) => return Ok(true),
            Err(err) if !path.try_exists()? => return Err(err),
            Err(_) => {} // Codex created the store first. Merge under its write lock.
        }
    }
    let mut db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    db.busy_timeout(Duration::from_secs(2))?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let changed = update(&tx, dir, project, threads)?;
    tx.commit()?;
    Ok(changed)
}

fn update(db: &Connection, dir: &Path, project: &Project, threads: &[String]) -> Result<bool> {
    let mut local = load(db, "local-projects", json!({}))?;
    let mut maps = load(db, MAPPING, json!({}))?;
    let mut order = load(db, "project-order", json!([]))?;
    let mut assignments = load(db, "thread-project-assignments", json!({}))?;
    let mut hosts = load(db, "thread-project-membership-host-ids", json!({}))?;
    let excluded = load(db, "projectless-thread-ids", json!([]))?;
    let home = dir.to_str().ok_or("invalid home")?;
    let host = maps
        .as_object()
        .unwrap()
        .keys()
        .find(|h| {
            h.strip_prefix("local:")
                .is_some_and(|path| key(path) == key(home))
        })
        .cloned()
        .unwrap_or_else(|| format!("local:{}", home.trim_start_matches(r"\\?\")));
    let map = maps
        .as_object_mut()
        .unwrap()
        .entry(host)
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or("invalid host mapping")?;
    let mut matches = map.iter().filter(|(_, v)| **v == project.id);
    let mapped = matches.next().map(|(id, _)| id.clone());
    if matches.next().is_some() {
        return Err("ambiguous mapping".into());
    }
    let paths = roots(project);
    let same_roots = |p: &Value| {
        let Some(items) = p["rootPaths"].as_array() else {
            return false;
        };
        let mut keys: Vec<_> = items.iter().filter_map(Value::as_str).map(key).collect();
        keys.sort();
        keys.len() == items.len()
            && keys == paths
            && (!paths.is_empty() || p["name"] == project.name)
    };
    let id = if let Some(id) = mapped {
        if local.get(&id).is_some_and(|p| !same_roots(p)) {
            return Err("project moved".into());
        }
        id
    } else {
        let mut candidates = local
            .as_object()
            .unwrap()
            .iter()
            .filter(|(_, p)| same_roots(p));
        match candidates.next() {
            Some((id, _)) if candidates.next().is_none() && !map.contains_key(id) => id.clone(),
            Some(_) => return Err("conflicting project".into()),
            None => Uuid::new_v4().to_string(),
        }
    };
    let mut changed = false;
    if !map.contains_key(&id) {
        map.insert(id.clone(), json!(project.id));
        save(db, GLOBAL, MAPPING, &maps)?;
        changed = true;
    }
    if local.get(&id).is_none() {
        let now = now_millis();
        local[&id] = json!({"id":id,"name":project.name,"rootPaths":project.roots,
            "createdAt":now,"updatedAt":now});
        save(db, GLOBAL, "local-projects", &local)?;
        changed = true;
    }
    let list = order.as_array_mut().unwrap();
    if !list.iter().any(|v| *v == id) {
        list.push(json!(id));
        save(db, GLOBAL, "project-order", &order)?;
        changed = true;
    }

    // Do not guess which signed-in owner to modify on multi-owner desktops.
    let mut stmt = db.prepare("SELECT scope,value FROM settings WHERE key=?1 AND scope LIKE 'electron-owner-atoms:%' LIMIT 2")?;
    let owners = stmt
        .query_map([ORDER], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if let [(scope, raw)] = owners.as_slice() {
        let mut sidebar: Vec<String> = serde_json::from_str(raw)?;
        let entry = format!("codex:project:{id}");
        if !sidebar.contains(&entry) {
            sidebar.push(entry);
            save(db, scope, ORDER, &json!(sidebar))?;
            changed = true;
        }
    }
    let mut linked = false;
    for thread in threads {
        if excluded.as_array().unwrap().iter().any(|v| v == thread)
            || hosts.get(thread).is_some_and(|v| v != "local")
            || assignments
                .get(thread)
                .is_some_and(|v| v["projectKind"] != "local" || v["projectId"] != id)
        {
            return Err("existing assignment".into());
        }
        if assignments.get(thread).is_none() || hosts.get(thread).is_none() {
            if assignments.get(thread).is_none() {
                assignments[thread] = json!({"projectKind":"local","projectId":id});
            }
            hosts[thread] = json!("local");
            linked = true;
        }
    }
    if linked {
        save(db, GLOBAL, "thread-project-assignments", &assignments)?;
        save(db, GLOBAL, "thread-project-membership-host-ids", &hosts)?;
    }
    Ok(changed || linked)
}

#[cfg(test)]
pub(super) fn fixture(dir: &Path) -> Connection {
    let db = Connection::open(dir.join(".codex-global-state.sqlite")).unwrap();
    db.execute_batch(SCHEMA).unwrap();
    save(
        &db,
        "electron-owner-atoms:test",
        ORDER,
        &json!(["codex:project:existing"]),
    )
    .unwrap();
    db
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn register_repair_and_rollback() {
        let dir = std::env::temp_dir().join(format!("multigpt-sidebar-{}", Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        let project = Project {
            id: "server".into(),
            name: "Sample".into(),
            roots: vec!["C:/Test".into()],
        };
        let ids = ["chat".to_string(), "second".to_string()];
        let legacy = dir.join(".codex-global-state.json");
        fs::write(&legacy, "{}").unwrap();
        assert!(register(&dir, &project, &ids).is_err());
        assert!(!dir.join(STORE).exists());
        fs::remove_file(legacy).unwrap();
        assert!(register(&dir, &project, &ids).unwrap());
        assert!(!register(&dir, &project, &ids).unwrap());
        let fresh = Connection::open(dir.join(STORE)).unwrap();
        assert_eq!(
            fresh
                .query_row("PRAGMA user_version", [], |r| r.get::<_, i32>(0))
                .unwrap(),
            1
        );
        assert_eq!(
            load(&fresh, "project-order", json!([]))
                .unwrap()
                .as_array()
                .unwrap()
                .len(),
            1
        );
        drop(fresh);
        fs::remove_file(dir.join(STORE)).unwrap();
        let db = fixture(&dir);
        save(&db, GLOBAL, "project-order", &json!(["existing"])).unwrap();
        save(
            &db,
            GLOBAL,
            "thread-project-assignments",
            &json!({"second":{"projectKind":"local","projectId":"existing"}}),
        )
        .unwrap();
        assert!(register(&dir, &project, &ids).is_err());
        assert_eq!(
            load(&db, "project-order", json!([])).unwrap(),
            json!(["existing"])
        );
        assert_eq!(load(&db, "local-projects", json!({})).unwrap(), json!({}));
        save(&db, GLOBAL, "thread-project-assignments", &json!({})).unwrap();
        assert!(register(&dir, &project, &ids).unwrap());
        let order = load(&db, "project-order", json!([])).unwrap();
        let local = order[1].as_str().unwrap();
        assert_ne!(local, "server");
        assert_eq!(order[0], "existing");
        assert_eq!(
            load(&db, "local-projects", json!({})).unwrap()[local]["rootPaths"],
            json!(project.roots)
        );
        let assignments = load(&db, "thread-project-assignments", json!({})).unwrap();
        for id in &ids {
            assert_eq!(assignments[id]["projectId"], local);
        }
        let raw: String = db
            .query_row("SELECT value FROM settings WHERE key=?1", [ORDER], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&raw).unwrap(),
            json!(["codex:project:existing", format!("codex:project:{local}")])
        );
        assert!(!register(&dir, &project, &ids).unwrap());
        save(&db, GLOBAL, "thread-project-assignments", &json!({})).unwrap();
        assert!(register(&dir, &project, &ids).unwrap());
        assert_eq!(load(&db, "project-order", json!([])).unwrap(), order);
        assert_eq!(
            load(&db, "thread-project-assignments", json!({})).unwrap(),
            assignments
        );
        drop(db);
        std::fs::remove_file(dir.join(".codex-global-state.sqlite")).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }
}
