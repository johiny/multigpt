use crate::{ops::legacy_to_profile, paths, AuthMode, Error, Profile, Result, Workspace};
use serde::Serialize;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

#[derive(Serialize)]
pub struct Candidate {
    key: String,
    pub name: String,
    pub home: String,
    source: &'static str,
    api: bool,
    #[serde(skip)]
    profile: Profile,
}

fn normalized(path: &Path) -> String {
    let resolved = path.canonicalize().unwrap_or_else(|_| path.to_owned());
    paths::normalize_for_match(&resolved.to_string_lossy()).trim_end_matches('\\').to_lowercase()
}

fn locations(profile: &Profile) -> [String; 2] {
    [normalized(Path::new(&profile.codex_home)), normalized(Path::new(&profile.user_data_dir))]
}

struct Scan {
    taken: HashSet<String>,
    ids: Vec<String>,
    matches: Vec<Candidate>,
    users: PathBuf,
}

impl Scan {
    fn new(known: &[Profile], users: PathBuf) -> Self {
        Self {
            taken: known.iter().flat_map(locations).collect(),
            ids: known.iter().map(|profile| profile.id.clone()).collect(),
            matches: Vec::new(),
            users,
        }
    }

    fn add(&mut self, mut profile: Profile, source: &'static str) {
        let home = Path::new(&profile.codex_home);
        if !home.is_absolute() || !home.is_dir() || self.taken.contains(&normalized(home)) { return; }
        let base = paths::slugify(&profile.id);
        profile.id = paths::unique_id(&base, &self.ids);
        if profile.user_data_dir.is_empty() {
            while self.users.join(&profile.id).exists() {
                self.ids.push(profile.id);
                profile.id = paths::unique_id(&base, &self.ids);
            }
            profile.user_data_dir = self.users.join(&profile.id).join("user-data").to_string_lossy().into_owned();
        }
        let user = Path::new(&profile.user_data_dir);
        if !user.is_absolute() || (user.exists() && !user.is_dir()) { return; }
        let [home_key, user_key] = locations(&profile);
        if home_key == user_key || self.taken.contains(&user_key) { return; }
        self.ids.push(profile.id.clone());
        self.taken.extend([home_key.clone(), user_key.clone()]);
        self.matches.push(Candidate {
            key: format!("{home_key}\0{user_key}"),
            name: profile.name.clone(), home: profile.codex_home.clone(), source,
            api: profile.auth_mode == AuthMode::ApiKey, profile,
        });
    }

    fn folder(&mut self, home: &Path, source: &'static str, paired: bool) {
        if !home.is_dir() { return; }
        let nested = home.ends_with("codex-home") || home.ends_with(".codex");
        if !home.join("auth.json").is_file() && !home.join("sessions").is_dir()
            && !(nested && home.join("config.toml").is_file()) { return; }
        let parent = home.parent().unwrap_or(home);
        let name = if source == "default" { "Codex" } else {
            let dir = if nested { parent } else { home };
            dir.file_name().and_then(|name| name.to_str()).unwrap_or("Codex")
        };
        let user = if paired { self.users.join(name).join("user-data") } else { parent.join("user-data") };
        let existing = if (paired || home.ends_with("codex-home")) && user.is_dir() { user } else { PathBuf::new() };
        if let Some(profile) = legacy_to_profile(&serde_json::json!({
            "id":name, "name":name, "paths":{"codexHome":home,"userDataDir":existing},
            "auth":{"mode":"chatgpt_account"}
        })) {
            self.add(profile, source);
        }
    }

    fn root(&mut self, root: &Path, paired: bool) -> Result<()> {
        let entries = std::fs::read_dir(root)?;
        if !paired {
            self.folder(root, "folder", false);
            self.folder(&root.join("codex-home"), "folder", false);
            self.folder(&root.join(".codex"), "folder", false);
        }
        let mut children = entries.flatten().filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
            .map(|entry| entry.path()).collect::<Vec<_>>();
        children.sort();
        for child in children {
            self.folder(&child.join("codex-home"), "folder", paired);
            if !paired {
                self.folder(&child.join(".codex"), "folder", false);
                self.folder(&child, "folder", false);
            }
        }
        Ok(())
    }
}

pub fn discover(known: &[Profile], folder: &str) -> Result<Vec<Candidate>> {
    let mut scan = Scan::new(known, paths::user_data_root());
    for profile in Workspace::legacy_profiles() { scan.add(profile, "manager"); }
    let root = paths::codex_profiles_root();
    if root.is_dir() { scan.root(&root, true)?; }
    scan.folder(&paths::default_codex_home(), "default", false);
    if !folder.trim().is_empty() {
        let custom = Path::new(folder.trim());
        if !custom.is_absolute() || (cfg!(windows) && folder.trim().starts_with(['\\','/'])) || !custom.is_dir() {
            return Err(Error::msg("invalid_folder"));
        }
        scan.root(custom, false)?;
    }
    Ok(scan.matches)
}

impl Workspace {
    pub fn import_home(&mut self, home: &Path) -> Result<String> {
        let home = std::path::absolute(home)?;
        let path = home.to_str().ok_or_else(|| Error::msg("Invalid profile path"))?;
        let candidates = discover(&self.data.profiles, path)?;
        let target = normalized(&home);
        let selected = candidates.iter()
            .find(|item| normalized(Path::new(&item.home)) == target)
            .ok_or_else(|| Error::msg("No new profile at this path. Check the output of discover."))?;
        let key = selected.key.clone();
        let id = selected.profile.id.clone();
        self.import_selected(candidates, vec![key])?;
        Ok(id)
    }

    pub fn import_selected(&mut self, candidates: Vec<Candidate>, selected: Vec<String>) -> Result<()> {
        let requested: HashSet<_> = selected.into_iter().collect();
        let additions: Vec<_> = candidates.into_iter().filter(|candidate| requested.contains(&candidate.key))
            .map(|candidate| candidate.profile).collect();
        let known: HashSet<_> = self.data.profiles.iter().flat_map(locations).collect();
        if additions.is_empty() || additions.len() != requested.len() || additions.iter().any(|profile|
            self.profile(&profile.id).is_some() || self.secrets.has(&profile.id)
            || locations(profile).iter().any(|dir| known.contains(dir))) {
            return Err(Error::msg("selection_changed"));
        }
        let before = self.data.profiles.len();
        self.data.profiles.extend(additions);
        if let Err(error) = self.save_profiles() {
            self.data.profiles.truncate(before);
            return Err(error);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn fixture(label: &str) -> Workspace {
        let dir = std::env::temp_dir().join(format!("multigpt-scan-{label}-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        Workspace::load_from(dir).unwrap()
    }

    #[test]
    fn selective_discovery_preserves_files_and_rejects_duplicates() {
        let mut ws = fixture("selection");
        let root = ws.data_dir.join("profiles");
        let users = ws.data_dir.join("users");
        let first = root.join("work").join("codex-home");
        let second = root.join("personal").join("codex-home");
        let user = users.join("work").join("user-data");
        fs::create_dir_all(&first).unwrap();
        fs::create_dir_all(&second).unwrap();
        fs::create_dir_all(&user).unwrap();
        fs::write(first.join("auth.json"), "dummy").unwrap();
        fs::write(second.join("config.toml"), "model = 'demo'").unwrap();
        let mut scan = Scan::new(&[],users.clone());
        scan.root(&root, true).unwrap();
        scan.root(&root, false).unwrap();
        assert_eq!(scan.matches.len(), 2);
        let work = scan.matches.iter().find(|item| item.name == "work").unwrap();
        let key = work.key.clone();
        assert_eq!(Path::new(&work.profile.user_data_dir), user);
        ws.import_selected(scan.matches, vec![key.clone()]).unwrap();
        let mut scan = Scan::new(&ws.data.profiles,users);
        scan.root(&root, true).unwrap();
        assert_eq!(scan.matches.len(), 1);
        assert!(ws.import_selected(scan.matches, vec![key]).is_err());
        assert_eq!(ws.data.profiles.len(), 1);
        assert!(ws.delete_profile("work",true).is_err());
        ws.delete_profile("work",false).unwrap();
        assert_eq!(fs::read_to_string(first.join("auth.json")).unwrap(),"dummy");
        assert!(!second.join("config.toml.bak").exists());
        assert!(user.exists());
        fs::remove_dir_all(ws.data_dir).unwrap();
    }

    #[test]
    fn import_home_only_links_the_requested_directory() {
        let mut workspace = fixture("exact");
        let root = workspace.data_dir.clone();
        let home = root.join("selected").join("codex-home");
        fs::create_dir_all(home.join("sessions")).unwrap();
        fs::create_dir_all(home.join("sibling").join("sessions")).unwrap();
        let id = workspace.import_home(&home).unwrap();
        assert_eq!(workspace.data.profiles.len(), 1);
        assert_eq!(Path::new(&workspace.profile(&id).unwrap().codex_home), home);
        assert!(workspace.import_home(&home).is_err());
        assert!(workspace.import_home(&root).is_err());
        drop(workspace);
        let stored = Workspace::load_from(root.clone()).unwrap();
        assert_eq!(stored.data.profiles.len(), 1);
        assert!(stored.profile(&id).unwrap().imported);
        drop(stored);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn standalone_homes_get_unique_ids_and_failed_import_rolls_back() {
        let mut ws = fixture("standalone");
        let mut scan = Scan::new(&[], ws.data_dir.join("users"));
        for parent in ["one","two"] {
            let home = ws.data_dir.join(parent).join("demo");
            fs::create_dir_all(home.join("sessions")).unwrap();
            scan.folder(&home,"folder",false);
        }
        assert_eq!(scan.matches.len(), 2);
        assert_ne!(scan.matches[0].profile.id,scan.matches[1].profile.id);
        assert_ne!(scan.matches[0].profile.user_data_dir,scan.matches[1].profile.user_data_dir);
        let keys = scan.matches.iter().map(|item| item.key.clone()).collect();
        fs::create_dir(&ws.profiles_path).unwrap();
        assert!(ws.import_selected(scan.matches, keys).is_err());
        assert!(ws.data.profiles.is_empty());
        fs::remove_dir_all(ws.data_dir).unwrap();
    }
}
