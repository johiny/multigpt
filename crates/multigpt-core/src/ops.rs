use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::config;
use crate::error::{Error, Result};
use crate::identity;
use crate::launcher;
use crate::model::*;
use crate::paths;
use crate::process;
use crate::secrets::SecretFile;

/// Resources copied from the stock `~/.codex` home when creating a profile.
/// History, logs, auth and caches are intentionally left out.
const INHERIT_ITEMS: &[&str] = &[
    "AGENTS.md",
    "plugins",
    "skills",
    "pets",
    "rules",
    "ambient-suggestions",
    "vendor_imports",
    "computer-use",
    "node_repl",
];

pub struct Workspace {
    pub(crate) _lock: std::fs::File,
    pub data_dir: PathBuf,
    pub profiles_path: PathBuf,
    pub settings_path: PathBuf,
    pub secrets_path: PathBuf,
    pub data: ProfilesFile,
    pub settings: Settings,
    pub secrets: SecretFile,
}

pub(crate) fn read_json_or_default<T: serde::de::DeserializeOwned + Default>(path: &Path) -> Result<T> {
    let raw = match std::fs::read(path) {
        Ok(raw) => raw,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(T::default()),
        Err(e) => return Err(Error::msg(format!("Cannot read {}: {e}", path.display()))),
    };
    serde_json::from_slice(&raw).map_err(|e| Error::msg(format!(
        "Cannot load {}: {e}. Restore the file and restart MultiGPT.", path.display()
    )))
}

fn write_json<T: serde::Serialize>(path: &Path, value: &T) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(value)?)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

fn sane_color(input: &str) -> String {
    let c = input.trim();
    if c.len() == 7
        && c.starts_with('#')
        && c.chars().skip(1).all(|ch| ch.is_ascii_hexdigit())
    {
        c.to_string()
    } else {
        DEFAULT_COLOR.to_string()
    }
}

fn validate_name(input: &str) -> Result<String> {
    let name = input.trim();
    if name.is_empty() {
        return Err(Error::msg("Profile name is required"));
    }
    if name.chars().count() > 80 {
        return Err(Error::msg("Profile name is too long (max 80 characters)"));
    }
    Ok(name.to_string())
}

fn endpoint_changed(old: &ProviderConfig, new: &ProviderConfig) -> bool {
    old.kind != new.kind || old.base_url.trim() != new.base_url.trim()
}

fn normalized_provider(input: &ProfileInput) -> Result<ProviderConfig> {
    let model = if input.model.trim().is_empty() {
        DEFAULT_MODEL.to_string()
    } else {
        input.model.trim().to_string()
    };
    let reasoning = if input.reasoning_effort.trim().is_empty() {
        DEFAULT_REASONING.to_string()
    } else {
        input.reasoning_effort.trim().to_string()
    };

    match input.auth_mode {
        AuthMode::ChatGptAccount => Ok(ProviderConfig {
            kind: ProviderKind::OfficialChatGpt,
            name: "ChatGPT Account".into(),
            base_url: String::new(),
            env_key: DEFAULT_ENV_KEY.into(),
            model,
            reasoning_effort: reasoning,
        }),
        AuthMode::ApiKey => match input.provider_kind {
            ProviderKind::OfficialOpenAiApi => Ok(ProviderConfig {
                kind: ProviderKind::OfficialOpenAiApi,
                name: {
                    let n = input.provider_name.trim();
                    if n.is_empty() { "OpenAI API".into() } else { n.to_string() }
                },
                base_url: {
                    let b = input.base_url.trim();
                    if b.is_empty() { OFFICIAL_OPENAI_BASE_URL.to_string() } else { b.to_string() }
                },
                env_key: {
                    let e = input.env_key.trim();
                    if e.is_empty() { DEFAULT_ENV_KEY.into() } else { e.to_string() }
                },
                model,
                reasoning_effort: reasoning,
            }),
            ProviderKind::CustomResponses => {
                let base_url = input.base_url.trim();
                if base_url.is_empty() {
                    return Err(Error::msg("Base URL is required for a Responses-compatible provider"));
                }
                if !(base_url.starts_with("http://") || base_url.starts_with("https://")) {
                    return Err(Error::msg("Base URL must start with http:// or https://"));
                }
                Ok(ProviderConfig {
                    kind: ProviderKind::CustomResponses,
                    name: {
                        let n = input.provider_name.trim();
                        if n.is_empty() { "Custom".into() } else { n.to_string() }
                    },
                    base_url: base_url.to_string(),
                    env_key: {
                        let e = input.env_key.trim();
                        if e.is_empty() { DEFAULT_ENV_KEY.into() } else { e.to_string() }
                    },
                    model,
                    reasoning_effort: reasoning,
                })
            }
            ProviderKind::OfficialChatGpt => Err(Error::msg(
                "Choose an API provider (OpenAI API or custom Responses endpoint) for API-key mode",
            )),
        },
    }
}

fn copy_dir_resources(src: &Path, dst: &Path) {
    if std::fs::create_dir_all(dst).is_err() {
        return;
    }
    let Ok(entries) = std::fs::read_dir(src) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        let from = entry.path();
        let to = dst.join(entry.file_name());
        if file_type.is_dir() {
            copy_dir_resources(&from, &to);
        } else if file_type.is_file() {
            let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
            if size > 4 * 1024 * 1024 && std::fs::hard_link(&from, &to).is_ok() {
                continue;
            }
            let _ = std::fs::copy(&from, &to);
        }
    }
}

fn inherit_resources(source_home: &Path, target_home: &Path) {
    for item in INHERIT_ITEMS {
        let from = source_home.join(item);
        if !from.exists() {
            continue;
        }
        let to = target_home.join(item);
        if from.is_dir() {
            copy_dir_resources(&from, &to);
        } else if from.is_file() {
            let _ = std::fs::copy(&from, &to);
        }
    }
}

impl Workspace {
    pub fn load() -> Result<Self> {
        Self::load_from(paths::data_dir())
    }

    pub(crate) fn load_from(data_dir: PathBuf) -> Result<Self> {
        paths::ensure_dir(&data_dir)?;
        let lock = std::fs::OpenOptions::new()
            .read(true).write(true).create(true).truncate(false)
            .open(data_dir.join("workspace.lock"))?;
        lock.lock()?;
        let profiles_path = data_dir.join("profiles.json");
        let settings_path = data_dir.join("settings.json");
        let secrets_path = data_dir.join("secrets.dat");
        let data: ProfilesFile = read_json_or_default(&profiles_path)?;
        let settings: Settings = read_json_or_default(&settings_path)?;
        let secrets = SecretFile::load(&secrets_path)?;
        Ok(Self {
            _lock: lock,
            data_dir,
            profiles_path,
            settings_path,
            secrets_path,
            data,
            settings,
            secrets,
        })
    }

    pub fn save_profiles(&self) -> Result<()> {
        write_json(&self.profiles_path, &self.data)
    }

    pub fn write_settings_file(&self) -> Result<()> {
        write_json(&self.settings_path, &self.settings)
    }

    pub fn profile(&self, id: &str) -> Option<&Profile> {
        self.data.profiles.iter().find(|p| p.id == id)
    }

    fn used_ids(&self) -> Vec<String> {
        let mut ids: Vec<String> = self.data.profiles.iter().map(|p| p.id.clone()).collect();
        for root in [paths::codex_profiles_root(), paths::user_data_root()] {
            if let Ok(entries) = std::fs::read_dir(root) {
                for entry in entries.flatten() {
                    if let Some(name) = entry.file_name().to_str() {
                        ids.push(name.to_string());
                    }
                }
            }
        }
        ids
    }

    pub fn ui_state(&self, detection: &Detection) -> UiState {
        let index = if self.data.profiles.is_empty() {
            process::ProcessIndex::default()
        } else {
            process::ProcessIndex::scan()
        };
        let profiles = self
            .data
            .profiles
            .iter()
            .map(|p| {
                let pids = index.pids(&p.user_data_dir);
                let config_path = Path::new(&p.codex_home).join("config.toml");
                let sandbox_mode = config::sandbox_mode(&config_path);
                ProfileView {
                    profile: p.clone(),
                    running: !pids.is_empty(),
                    pids,
                    identity: identity::read_identity(Path::new(&p.codex_home)),
                    sandbox_ok: sandbox_mode.as_deref() == Some(config::MXC_SANDBOX),
                    sandbox_mode,
                    has_api_key: self.secrets.has(&p.id),
                    config_exists: config_path.is_file(),
                }
            })
            .collect();
        UiState {
            profiles,
            settings: self.settings.clone(),
            detection: detection.clone(),
            data_dir: self.data_dir.to_string_lossy().into_owned(),
            default_codex_home: paths::default_codex_home().to_string_lossy().into_owned(),
            version: env!("CARGO_PKG_VERSION").to_string(),
        }
    }

    pub fn save_profile(&mut self, input: ProfileInput) -> Result<Profile> {
        match &input.id {
            Some(id) if !id.trim().is_empty() => self.update_profile(&input),
            _ => self.create_profile(&input),
        }
    }

    fn create_profile(&mut self, input: &ProfileInput) -> Result<Profile> {
        let name = validate_name(&input.name)?;
        let provider = normalized_provider(input)?;
        let used = self.used_ids();
        let id = paths::unique_id(&paths::slugify(&name), &used);

        let codex_home = paths::codex_profiles_root().join(&id).join("codex-home");
        let user_data_dir = paths::user_data_root().join(&id).join("user-data");
        paths::ensure_dir(&codex_home)?;
        paths::ensure_dir(&user_data_dir)?;

        let default_home = paths::default_codex_home();
        if input.inherit_resources {
            inherit_resources(&default_home, &codex_home);
        }
        let config_path = codex_home.join("config.toml");
        if input.inherit_resources {
            let source_config = default_home.join("config.toml");
            if source_config.is_file() {
                let _ = std::fs::copy(&source_config, &config_path);
            }
        }
        config::apply_profile_config(
            &config_path,
            &provider,
            input.auth_mode,
            input.fix_sandbox_mxc,
        )?;

        let launcher_path = launcher::create(&paths::launcher_dir(), &name, &id)?;

        let now = paths::now_rfc3339();
        let profile = Profile {
            imported: false,
            group: input.group.trim().chars().take(32).collect(),
            activations: 0,
            id: id.clone(),
            name,
            color: sane_color(&input.color),
            auth_mode: input.auth_mode,
            provider,
            codex_home: codex_home.to_string_lossy().into_owned(),
            user_data_dir: user_data_dir.to_string_lossy().into_owned(),
            launcher_path: launcher_path.to_string_lossy().into_owned(),
            app_path: input
                .app_path
                .as_deref()
                .map(str::trim)
                .filter(|p| !p.is_empty())
                .map(str::to_string),
            last_launched_at: None,
            last_pid: None,
            created_at: now.clone(),
            updated_at: now,
        };

        if input.auth_mode == AuthMode::ApiKey {
            if let Some(key) = input.api_key.as_deref().map(str::trim).filter(|k| !k.is_empty()) {
                self.secrets.set(&self.secrets_path, &id, key)?;
            }
        }

        self.data.profiles.push(profile.clone());
        self.save_profiles()?;
        Ok(profile)
    }

    fn update_profile(&mut self, input: &ProfileInput) -> Result<Profile> {
        let id = input
            .id
            .as_deref()
            .ok_or_else(|| Error::msg("Profile id is required"))?;
        let name = validate_name(&input.name)?;
        let mut provider = normalized_provider(input)?;
        let Some(index) = self.data.profiles.iter().position(|p| p.id == id) else {
            return Err(Error::msg("Profile not found"));
        };

        let old = &self.data.profiles[index];
        provider.model.clone_from(&old.provider.model);
        provider.reasoning_effort.clone_from(&old.provider.reasoning_effort);
        let key = input.api_key.as_deref().map(str::trim).filter(|k| !k.is_empty());
        let changed = input.auth_mode == AuthMode::ApiKey && endpoint_changed(&old.provider, &provider);
        if changed && self.secrets.has(id) && key.is_none() {
            return Err(Error::msg("Enter a new API key when changing provider or base URL."));
        }
        let old_name = old.name.clone();
        let old_launcher = old.launcher_path.clone();
        let codex_home = PathBuf::from(&self.data.profiles[index].codex_home);
        paths::ensure_dir(&codex_home)?;
        let previous = if changed && self.secrets.has(id) {
            // A crash during an endpoint change must never expose the old key to the new provider.
            let previous = self.secrets.clone();
            self.secrets.remove(&self.secrets_path, id)?;
            Some(previous)
        } else {
            None
        };
        let config_path = codex_home.join("config.toml");
        if let Err(err) = config::apply_profile_config(
            &config_path,
            &provider,
            input.auth_mode,
            input.fix_sandbox_mxc,
        ) {
            if let Some(previous) = previous {
                previous.save(&self.secrets_path)?;
                self.secrets = previous;
            }
            return Err(err);
        }

        if input.auth_mode == AuthMode::ChatGptAccount {
            self.secrets.remove(&self.secrets_path, id)?;
        }

        let dir = paths::launcher_dir();
        let old_path = Path::new(&old_launcher);
        let replace = old_name != name && launcher::owned(old_path, &dir, id);
        let new_launcher = if replace || old_launcher.is_empty() {
            launcher::create(&dir, &name, id)?
        } else {
            old_path.to_path_buf()
        };

        let now = paths::now_rfc3339();
        let profile = &mut self.data.profiles[index];
        profile.name = name;
        profile.color = sane_color(&input.color);
        profile.group = input.group.trim().chars().take(32).collect();
        profile.auth_mode = input.auth_mode;
        profile.provider = provider;
        profile.updated_at = now;
        profile.launcher_path = new_launcher.to_string_lossy().into_owned();
        if let Some(app_path) = input.app_path.as_deref() {
            profile.app_path = {
                let trimmed = app_path.trim();
                if trimmed.is_empty() { None } else { Some(trimmed.to_string()) }
            };
        }
        let updated = profile.clone();
        self.save_profiles()?;
        if replace {
            let _ = std::fs::remove_file(old_path);
        }
        if input.auth_mode == AuthMode::ApiKey {
            if let Some(key) = key {
                self.secrets.set(&self.secrets_path, id, key)?;
            }
        }
        Ok(updated)
    }

    pub(crate) fn start_desktop(&self, profile: &Profile, detection: &Detection) -> Result<u32> {
        let exe = match profile.app_path.as_deref().filter(|p| Path::new(p).is_file()) {
            Some(path) => path.to_string(),
            None => detection.app_path.clone().ok_or_else(|| {
                Error::msg("ChatGPT / Codex desktop app not found. Set its path in Settings.")
            })?,
        };
        let key = if profile.auth_mode == AuthMode::ApiKey {
            self.secrets.get(&profile.id)
        } else {
            None
        };
        process::launch(profile, &exe, key.as_deref())
    }

    pub fn launch_profile(&mut self, id: &str, detection: &Detection) -> Result<u32> {
        let Some(index) = self.data.profiles.iter().position(|p| p.id == id) else {
            return Err(Error::msg("Profile not found"));
        };
        let pid = self.start_desktop(&self.data.profiles[index], detection)?;
        let now = paths::now_rfc3339();
        let p = &mut self.data.profiles[index];
        p.last_pid = Some(pid);
        p.last_launched_at = Some(now.clone());
        p.activations = p.activations.saturating_add(1);
        p.updated_at = now;
        self.save_profiles()?;
        Ok(pid)
    }

    pub fn record_switch(&mut self, id: &str) -> Result<()> {
        let profile = self.data.profiles.iter_mut().find(|p| p.id == id)
            .ok_or_else(|| Error::msg("Profile not found"))?;
        profile.last_launched_at = Some(paths::now_rfc3339());
        profile.activations = profile.activations.saturating_add(1);
        self.save_profiles()
    }

    pub fn stop_profile(&mut self, id: &str) -> Result<u32> {
        let Some(index) = self.data.profiles.iter().position(|p| p.id == id) else {
            return Err(Error::msg("Profile not found"));
        };
        let dir = &self.data.profiles[index].user_data_dir;
        let pids = process::running_pids(dir);
        if pids.is_empty() {
            return Err(Error::msg("No matching ChatGPT or Codex process found."));
        }
        let stopped = process::stop(&pids);
        if stopped == 0 || !process::running_pids(dir).is_empty() {
            return Err(Error::msg("Could not confirm that the profile stopped."));
        }
        self.data.profiles[index].last_pid = None;
        self.save_profiles()?;
        Ok(stopped)
    }

    pub fn repair_sandbox(&mut self, id: &str) -> Result<()> {
        let Some(profile) = self.profile(id) else {
            return Err(Error::msg("Profile not found"));
        };
        let config_path = PathBuf::from(&profile.codex_home).join("config.toml");
        config::repair_sandbox(&config_path)
    }

    pub fn delete_profile(&mut self, id: &str, delete_data: bool) -> Result<Vec<String>> {
        let Some(profile) = self.profile(id).cloned() else {
            return Err(Error::msg("Profile not found"));
        };
        if !process::running_pids(&profile.user_data_dir).is_empty() {
            return Err(Error::msg(
                "This profile is running. Close its window before deleting it.",
            ));
        }
        let mut removed = Vec::new();
        if delete_data {
            if profile.imported {
                return Err(Error::msg("Imported folders must be kept."));
            }
            let dirs = [
                (Path::new(&profile.codex_home), paths::codex_profiles_root(), "codex-home"),
                (Path::new(&profile.user_data_dir), paths::user_data_root(), "user-data"),
            ];
            // Validate both paths before touching either directory.
            for (dir, root, leaf) in &dirs {
                if !dir.try_exists()? {
                    continue;
                }
                let target = dir.canonicalize()?;
                let shared = self.data.profiles.iter().filter(|other| other.id != id).any(|other| {
                    [&other.codex_home, &other.user_data_dir].into_iter().any(|path| {
                        Path::new(path).canonicalize().is_ok_and(|p| p.starts_with(&target) || target.starts_with(p))
                    })
                });
                if shared || !paths::managed_dir(dir, root, id, leaf) {
                    return Err(Error::msg("Data is shared or outside this profile. Remove the profile without deleting files."));
                }
            }
            for (dir, _, _) in dirs {
                if dir.try_exists()? {
                    std::fs::remove_dir_all(dir)?;
                    removed.push(dir.to_string_lossy().into_owned());
                    if let Some(parent) = dir.parent() {
                        let _ = std::fs::remove_dir(parent);
                    }
                }
            }
            let path = Path::new(&profile.launcher_path);
            if launcher::owned(path, &paths::launcher_dir(), id) {
                std::fs::remove_file(path)?;
                removed.push(profile.launcher_path.clone());
            }
        }
        self.secrets.remove(&self.secrets_path, id)?;
        self.data.profiles.retain(|p| p.id != id);
        self.save_profiles()?;
        Ok(removed)
    }

    pub fn set_app_path_override(&mut self, override_path: Option<String>) -> Result<()> {
        let value = override_path
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        if let Some(path) = &value {
            if !Path::new(path).exists() {
                return Err(Error::msg("That path does not exist"));
            }
        }
        self.settings.app_path_override = value;
        self.write_settings_file()
    }

    // ---- Codex Profile Manager (legacy) import ----

    pub(crate) fn legacy_profiles() -> Vec<Profile> {
        let Ok(raw) = std::fs::read_to_string(paths::legacy_manager_profiles_file()) else {
            return Vec::new();
        };
        let Ok(root) = serde_json::from_str::<Value>(&raw) else {
            return Vec::new();
        };
        root.get("profiles")
            .and_then(|v| v.as_array())
            .map(|items| {
                items
                    .iter()
                    .filter_map(legacy_to_profile)
                    .filter(|p| !p.codex_home.is_empty())
                    .collect()
            })
            .unwrap_or_default()
    }

}

pub(crate) fn legacy_to_profile(v: &Value) -> Option<Profile> {
    let id = v.get("id")?.as_str()?.trim().to_string();
    if id.is_empty() {
        return None;
    }
    let name = v
        .get("name")
        .and_then(|x| x.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&id)
        .to_string();
    let paths_v = v.get("paths");
    let codex_home = paths_v?
        .get("codexHome")
        .and_then(|x| x.as_str())?
        .to_string();
    let user_data_dir = paths_v
        .and_then(|p| p.get("userDataDir"))
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_string();
    let app_path = paths_v
        .and_then(|p| p.get("codexAppPath"))
        .and_then(|x| x.as_str())
        .map(str::to_string)
        .filter(|p| Path::new(p).is_file());
    let launcher_path = paths_v
        .and_then(|p| p.get("launcherPath"))
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_string();

    let auth_mode = match v.pointer("/auth/mode").and_then(|x| x.as_str()) {
        Some("chatgpt_account") => AuthMode::ChatGptAccount,
        _ => AuthMode::ApiKey,
    };
    let pv = v.get("provider");
    let provider = if auth_mode == AuthMode::ChatGptAccount {
        let mut cfg = ProviderConfig::default_chatgpt();
        if let Some(model) = pv.and_then(|p| p.get("model")).and_then(|x| x.as_str()) {
            if !model.trim().is_empty() {
                cfg.model = model.trim().to_string();
            }
        }
        if let Some(reasoning) = pv
            .and_then(|p| p.get("reasoningEffort"))
            .and_then(|x| x.as_str())
        {
            if !reasoning.trim().is_empty() {
                cfg.reasoning_effort = reasoning.trim().to_string();
            }
        }
        cfg
    } else {
        let ptype = pv.and_then(|p| p.get("type")).and_then(|x| x.as_str()).unwrap_or("");
        let pid = pv.and_then(|p| p.get("id")).and_then(|x| x.as_str()).unwrap_or("");
        let display = pv
            .and_then(|p| p.get("displayName"))
            .and_then(|x| x.as_str())
            .unwrap_or("");
        let kind = if ptype == "official_openai" || pid == "openai" {
            ProviderKind::OfficialOpenAiApi
        } else {
            ProviderKind::CustomResponses
        };
        let base_url = ["baseUrl", "base_url", "baseURL", "baseUrlHttp", "url"]
            .iter()
            .find_map(|key| pv.and_then(|p| p.get(*key)).and_then(|x| x.as_str()))
            .unwrap_or("")
            .to_string();
        let base_url = if base_url.is_empty() && kind == ProviderKind::OfficialOpenAiApi {
            OFFICIAL_OPENAI_BASE_URL.to_string()
        } else {
            base_url
        };
        let env_key = pv
            .and_then(|p| p.get("envKeyName"))
            .and_then(|x| x.as_str())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(DEFAULT_ENV_KEY)
            .to_string();
        let model = pv
            .and_then(|p| p.get("model"))
            .and_then(|x| x.as_str())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(DEFAULT_MODEL)
            .to_string();
        let reasoning = pv
            .and_then(|p| p.get("reasoningEffort"))
            .and_then(|x| x.as_str())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(DEFAULT_REASONING)
            .to_string();
        ProviderConfig {
            kind,
            name: if display.trim().is_empty() {
                if kind == ProviderKind::OfficialOpenAiApi {
                    "OpenAI API".into()
                } else {
                    "Custom".into()
                }
            } else {
                display.trim().to_string()
            },
            base_url,
            env_key,
            model,
            reasoning_effort: reasoning,
        }
    };

    let color = v
        .pointer("/appearance/iconBackgroundColor")
        .and_then(|x| x.as_str())
        .map(sane_color)
        .unwrap_or_else(|| DEFAULT_COLOR.to_string());
    let created_at = v
        .pointer("/timestamps/createdAt")
        .and_then(|x| x.as_str())
        .map(str::to_string)
        .unwrap_or_else(paths::now_rfc3339);
    let updated_at = v
        .pointer("/timestamps/updatedAt")
        .and_then(|x| x.as_str())
        .map(str::to_string)
        .unwrap_or_else(|| created_at.clone());

    Some(Profile {
        imported: true,
        group: String::new(),
        activations: 0,
        id,
        name,
        color,
        auth_mode,
        provider,
        codex_home,
        user_data_dir,
        launcher_path,
        app_path,
        last_launched_at: None,
        last_pid: None,
        created_at,
        updated_at,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corrupt_files_are_never_treated_as_missing() {
        let path = std::env::temp_dir().join(format!("multigpt-corrupt-{}.json", std::process::id()));
        for content in ["{", "{}", "null"] {
            std::fs::write(&path, content).unwrap();
            assert!(read_json_or_default::<ProfilesFile>(&path).is_err());
            assert!(SecretFile::load(&path).is_err());
            assert_eq!(std::fs::read_to_string(&path).unwrap(), content);
        }
        std::fs::remove_file(&path).unwrap();
        assert!(read_json_or_default::<ProfilesFile>(&path).unwrap().profiles.is_empty());
    }

    #[test]
    fn concurrent_workspace_updates_preserve_both_writes() {
        let dir = std::env::temp_dir().join(format!("multigpt-lock-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let start = std::sync::Barrier::new(2);
        std::thread::scope(|scope| {
            for id in ["gui", "cli"] {
                let folder = dir.clone();
                let ready = &start;
                scope.spawn(move || {
                    ready.wait();
                    let mut workspace = Workspace::load_from(folder.clone()).unwrap();
                    let profile = legacy_to_profile(&serde_json::json!({
                        "id": id, "name": id, "paths": {"codexHome": folder.join(id)},
                        "auth": {"mode": "chatgpt_account"}
                    })).unwrap();
                    workspace.data.profiles.push(profile);
                    workspace.save_profiles().unwrap();
                });
            }
        });
        let stored = Workspace::load_from(dir.clone()).unwrap();
        assert!(stored.profile("gui").is_some());
        assert!(stored.profile("cli").is_some());
        drop(stored);
        std::fs::remove_file(dir.join("workspace.lock")).unwrap();
        std::fs::remove_file(dir.join("profiles.json")).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn old_profiles_count_switches_and_persist_groups() {
        let dir = std::env::temp_dir().join(format!("multigpt-count-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let mut profile: Profile = serde_json::from_value(serde_json::json!({
            "id":"demo", "name":"Demo", "auth_mode":"chat_gpt_account",
            "provider": ProviderConfig::default_openai_api(),
            "codex_home":"demo", "user_data_dir":"demo",
            "created_at":"", "updated_at":""
        })).unwrap();
        assert_eq!(profile.activations, 0);
        assert!(profile.group.is_empty());
        profile.group = "Personal".into();
        let mut workspace = Workspace::load_from(dir.clone()).unwrap();
        workspace.data.profiles.push(profile);
        workspace.record_switch("demo").unwrap();
        assert!(workspace.record_switch("missing").is_err());
        workspace.record_switch("demo").unwrap();
        let stored: ProfilesFile = read_json_or_default(&workspace.profiles_path).unwrap();
        assert_eq!(stored.profiles[0].activations, 2);
        assert_eq!(stored.profiles[0].group, "Personal");
        assert!(std::fs::File::open(dir.join("workspace.lock")).unwrap().try_lock().is_err());
        drop(workspace);
        let reloaded = Workspace::load_from(dir.clone()).unwrap();
        assert_eq!(reloaded.data.profiles[0].activations, 2);
        drop(reloaded);
        std::fs::remove_file(dir.join("workspace.lock")).unwrap();
        std::fs::remove_file(dir.join("profiles.json")).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn changing_endpoints_requires_fresh_credentials() {
        let old = ProviderConfig::default_openai_api();
        let mut new = old.clone();
        new.model = "other".into();
        assert!(!endpoint_changed(&old, &new));
        new.kind = ProviderKind::CustomResponses;
        assert!(endpoint_changed(&old, &new));
        let mut changed = new.clone();
        changed.base_url = "https://example.test".into();
        assert!(endpoint_changed(&new, &changed));
    }

    #[cfg(windows)]
    #[test]
    fn failed_provider_edit_preserves_key_and_config() {
        let dir = std::env::temp_dir().join(format!("multigpt-edit-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let config = dir.join("config.toml");
        std::fs::write(&config, "[broken").unwrap();
        let profile = legacy_to_profile(&serde_json::json!({
            "id": "demo", "name": "Demo",
            "paths": {"codexHome": dir},
            "provider": {"type": "official_openai"},
            "auth": {"mode": "api_key"}
        })).unwrap();
        let mut ws = Workspace::load_from(dir.clone()).unwrap();
        ws.data.profiles.push(profile);
        ws.secrets.set(&ws.secrets_path, "demo", "old").unwrap();
        let mut input: ProfileInput = serde_json::from_value(serde_json::json!({
            "id": "demo", "name": "Demo", "auth_mode": "api_key",
            "provider_kind": "custom_responses", "base_url": "https://example.test"
        })).unwrap();
        assert!(ws.update_profile(&input).unwrap_err().to_string().contains("new API key"));
        input.api_key = Some("replacement".into());
        assert!(matches!(ws.update_profile(&input), Err(Error::Toml(_))));
        let stored = SecretFile::load(&ws.secrets_path).unwrap();
        assert_eq!(stored.get("demo").as_deref(), Some("old"));
        assert_eq!(std::fs::read_to_string(&config).unwrap(), "[broken");
        std::fs::remove_file(config).unwrap();
        drop(ws);
        std::fs::remove_file(dir.join("workspace.lock")).unwrap();
        std::fs::remove_file(dir.join("secrets.dat")).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn legacy_import_maps_fields() {
        let raw = r##"{
            "id": "mudamuda-puche-bussiness",
            "name": "mudamuda (puche bussiness) ",
            "paths": {
                "codexAppPath": "C:\\missing\\ChatGPT.exe",
                "codexHome": "C:\\Users\\johin\\.codex-profiles\\mudamuda-puche-bussiness\\codex-home",
                "userDataDir": "C:\\Users\\johin\\AppData\\Roaming\\Codex Profiles\\mudamuda-puche-bussiness\\user-data",
                "launcherPath": "C:\\Users\\johin\\Desktop\\Codex Profiles\\mudamuda (puche bussiness) .cmd"
            },
            "provider": { "type": "official_openai", "id": "openai", "model": "gpt-5.2", "reasoningEffort": "medium" },
            "auth": { "mode": "chatgpt_account" },
            "appearance": { "iconBackgroundColor": "#34C759" },
            "timestamps": { "createdAt": "2026-12-19T18:47:27.293Z", "updatedAt": "2026-12-20T01:51:00.654Z" }
        }"##;
        let v: Value = serde_json::from_str(raw).unwrap();
        let p = legacy_to_profile(&v).unwrap();
        assert_eq!(p.id, "mudamuda-puche-bussiness");
        assert_eq!(p.auth_mode, AuthMode::ChatGptAccount);
        assert_eq!(p.provider.kind, ProviderKind::OfficialChatGpt);
        assert_eq!(p.provider.model, "gpt-5.2");
        assert_eq!(p.color, "#34C759");
        assert!(p.app_path.is_none(), "missing exe should not be kept");
        assert_eq!(p.created_at, "2026-12-19T18:47:27.293Z");
    }

    #[test]
    fn legacy_import_maps_custom_provider() {
        let raw = r#"{
            "id": "proxy",
            "name": "Proxy",
            "paths": { "codexHome": "C:\\tmp\\proxy\\codex-home", "userDataDir": "" },
            "provider": { "type": "custom_responses", "id": "su8", "displayName": "Su8", "baseUrl": "https://api.example/v1", "envKeyName": "OPENAI_API_KEY", "model": "gpt-5.2", "reasoningEffort": "high" },
            "auth": { "mode": "api_key" }
        }"#;
        let v: Value = serde_json::from_str(raw).unwrap();
        let p = legacy_to_profile(&v).unwrap();
        assert_eq!(p.auth_mode, AuthMode::ApiKey);
        assert_eq!(p.provider.kind, ProviderKind::CustomResponses);
        assert_eq!(p.provider.base_url, "https://api.example/v1");
        assert_eq!(p.provider.name, "Su8");
        assert_eq!(p.activations, 0);
        assert!(p.group.is_empty());
        assert_eq!(p.provider.reasoning_effort, "high");
    }

    #[test]
    fn sane_colors() {
        assert_eq!(sane_color("#a1b2c3"), "#a1b2c3");
        assert_eq!(sane_color("red"), DEFAULT_COLOR);
        assert_eq!(sane_color("#12345"), DEFAULT_COLOR);
    }
}
