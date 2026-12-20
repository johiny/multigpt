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
    pub data_dir: PathBuf,
    pub profiles_path: PathBuf,
    pub settings_path: PathBuf,
    pub secrets_path: PathBuf,
    pub data: ProfilesFile,
    pub settings: Settings,
    pub secrets: SecretFile,
}

fn read_json_or_default<T>(path: &Path) -> T
where
    T: serde::de::DeserializeOwned + Default,
{
    match std::fs::read_to_string(path) {
        Ok(raw) => match serde_json::from_str::<T>(&raw) {
            Ok(value) => value,
            Err(_) => {
                let _ = std::fs::copy(path, path.with_extension("json.corrupt"));
                T::default()
            }
        },
        Err(_) => T::default(),
    }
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
    pub fn load() -> Self {
        let data_dir = paths::data_dir();
        let profiles_path = data_dir.join("profiles.json");
        let settings_path = data_dir.join("settings.json");
        let secrets_path = data_dir.join("secrets.dat");
        let data: ProfilesFile = read_json_or_default(&profiles_path);
        let settings: Settings = read_json_or_default(&settings_path);
        let secrets = SecretFile::load(&secrets_path);
        Self {
            data_dir,
            profiles_path,
            settings_path,
            secrets_path,
            data,
            settings,
            secrets,
        }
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
        let profiles = self
            .data
            .profiles
            .iter()
            .map(|p| {
                let pids = process::running_pids(&p.user_data_dir);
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
        let pending = self.pending_manager_ids().len() as u32;
        UiState {
            profiles,
            settings: self.settings.clone(),
            detection: detection.clone(),
            manager_import: ManagerImportInfo {
                available: paths::legacy_manager_profiles_file().is_file(),
                pending,
            },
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

        let launcher_path = paths::launcher_dir().join(launcher::launcher_file_name(&name));
        let exe = std::env::current_exe()
            .map_err(|e| Error::msg(format!("Cannot resolve manager executable: {e}")))?;
        launcher::write_launcher(&launcher_path, &exe, &id)?;

        let now = paths::now_rfc3339();
        let profile = Profile {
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
        let provider = normalized_provider(input)?;
        let Some(index) = self.data.profiles.iter().position(|p| p.id == id) else {
            return Err(Error::msg("Profile not found"));
        };

        let old_name = self.data.profiles[index].name.clone();
        let old_launcher = self.data.profiles[index].launcher_path.clone();
        let codex_home = PathBuf::from(&self.data.profiles[index].codex_home);
        paths::ensure_dir(&codex_home)?;
        let config_path = codex_home.join("config.toml");
        config::apply_profile_config(
            &config_path,
            &provider,
            input.auth_mode,
            input.fix_sandbox_mxc,
        )?;

        if input.auth_mode == AuthMode::ChatGptAccount {
            self.secrets.remove(&self.secrets_path, id)?;
        } else if let Some(key) = input.api_key.as_deref().map(str::trim).filter(|k| !k.is_empty()) {
            self.secrets.set(&self.secrets_path, id, key)?;
        }

        let exe = std::env::current_exe()
            .map_err(|e| Error::msg(format!("Cannot resolve manager executable: {e}")))?;
        let new_launcher = if old_launcher.is_empty() || old_name != name {
            let path = paths::launcher_dir().join(launcher::launcher_file_name(&name));
            let old_path = Path::new(&old_launcher);
            if old_launcher != path.to_string_lossy()
                && old_path.parent() == Some(paths::launcher_dir().as_path())
            {
                let _ = std::fs::remove_file(old_path);
            }
            path
        } else {
            PathBuf::from(&old_launcher)
        };
        if let Err(err) = launcher::write_launcher(&new_launcher, &exe, id) {
            eprintln!("codex-profiles: could not write launcher: {err}");
        }

        let now = paths::now_rfc3339();
        let profile = &mut self.data.profiles[index];
        profile.name = name;
        profile.color = sane_color(&input.color);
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
        Ok(updated)
    }

    pub fn launch_profile(&mut self, id: &str, detection: &Detection) -> Result<u32> {
        let Some(index) = self.data.profiles.iter().position(|p| p.id == id) else {
            return Err(Error::msg("Profile not found"));
        };
        let profile = self.data.profiles[index].clone();
        let exe = match profile.app_path.as_deref().filter(|p| Path::new(p).is_file()) {
            Some(path) => path.to_string(),
            None => detection.app_path.clone().ok_or_else(|| {
                Error::msg("ChatGPT / Codex desktop app not found. Set its path in Settings.")
            })?,
        };
        let key = if profile.auth_mode == AuthMode::ApiKey {
            self.secrets.get(id)
        } else {
            None
        };
        let pid = process::launch(&profile, &exe, key.as_deref())?;
        let now = paths::now_rfc3339();
        let p = &mut self.data.profiles[index];
        p.last_pid = Some(pid);
        p.last_launched_at = Some(now.clone());
        p.updated_at = now;
        self.save_profiles()?;
        Ok(pid)
    }

    pub fn stop_profile(&mut self, id: &str) -> Result<u32> {
        let Some(index) = self.data.profiles.iter().position(|p| p.id == id) else {
            return Err(Error::msg("Profile not found"));
        };
        let mut pids = process::running_pids(&self.data.profiles[index].user_data_dir);
        if pids.is_empty() {
            if let Some(pid) = self.data.profiles[index].last_pid {
                if pid != 0 {
                    pids.push(pid);
                }
            }
        }
        let stopped = if pids.is_empty() {
            0
        } else {
            process::stop(&pids)
        };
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
            let allowed: [(PathBuf, &str); 2] = [
                (PathBuf::from(&profile.codex_home), "codex_home"),
                (PathBuf::from(&profile.user_data_dir), "user_data_dir"),
            ];
            for (dir, _) in allowed {
                if dir.as_os_str().is_empty() || !dir.exists() {
                    continue;
                }
                let within_codex_profiles =
                    paths::is_within(&dir, &paths::codex_profiles_root());
                let within_user_data = paths::is_within(&dir, &paths::user_data_root());
                if !within_codex_profiles && !within_user_data {
                    continue;
                }
                if dir == paths::default_codex_home() || dir == paths::home_dir() {
                    continue;
                }
                if std::fs::remove_dir_all(&dir).is_ok() {
                    removed.push(dir.to_string_lossy().into_owned());
                    // Clean up the now-empty per-profile parent folder when possible.
                    if let Some(parent) = dir.parent() {
                        if parent != paths::codex_profiles_root().as_path()
                            && parent != paths::user_data_root().as_path()
                        {
                            let _ = std::fs::remove_dir(parent);
                        }
                    }
                }
            }
        }
        if !profile.launcher_path.is_empty() && Path::new(&profile.launcher_path).is_file() {
            if std::fs::remove_file(&profile.launcher_path).is_ok() {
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

    fn legacy_profiles(&self) -> Vec<Profile> {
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

    pub fn pending_manager_ids(&self) -> Vec<String> {
        self.legacy_profiles()
            .into_iter()
            .filter(|p| !self.data.profiles.iter().any(|x| x.id == p.id))
            .map(|p| p.id)
            .collect()
    }

    pub fn import_manager_profiles(&mut self) -> Result<u32> {
        let incoming = self.legacy_profiles();
        let mut added = 0u32;
        for profile in incoming {
            if self.data.profiles.iter().any(|x| x.id == profile.id) {
                continue;
            }
            self.data.profiles.push(profile);
            added += 1;
        }
        if added > 0 {
            self.save_profiles()?;
        }
        Ok(added)
    }
}

fn legacy_to_profile(v: &Value) -> Option<Profile> {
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
        assert_eq!(p.provider.reasoning_effort, "high");
    }

    #[test]
    fn sane_colors() {
        assert_eq!(sane_color("#a1b2c3"), "#a1b2c3");
        assert_eq!(sane_color("red"), DEFAULT_COLOR);
        assert_eq!(sane_color("#12345"), DEFAULT_COLOR);
    }
}
