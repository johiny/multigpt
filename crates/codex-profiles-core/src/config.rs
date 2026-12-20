use std::path::Path;

use toml_edit::{value, DocumentMut, Item, Table};

use crate::error::Result;
use crate::model::{AuthMode, ProviderConfig, ProviderKind};

/// Sandbox mode that works for cloned homes without an elevated Windows service.
pub const MXC_SANDBOX: &str = "mxc";

fn read_optional_document(path: &Path) -> Result<DocumentMut> {
    match std::fs::read_to_string(path) {
        Ok(raw) => Ok(raw.parse::<DocumentMut>()?),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(DocumentMut::new()),
        Err(e) => Err(e.into()),
    }
}

fn write_document(path: &Path, doc: &DocumentMut) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    if path.exists() {
        let backup = path.with_file_name("config.toml.bak");
        let _ = std::fs::copy(path, backup);
    }
    let tmp = path.with_file_name("config.toml.tmp");
    std::fs::write(&tmp, doc.to_string())?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

fn table_mut<'a>(parent: &'a mut Table, key: &str) -> &'a mut Table {
    let needs_new = !parent.get(key).map(|item| item.is_table()).unwrap_or(false);
    if needs_new {
        let _ = parent.insert(key, Item::Table(Table::new()));
    }
    parent
        .get_mut(key)
        .and_then(|item| item.as_table_mut())
        .expect("table was just created")
}

/// Ensure `[windows] sandbox = "mxc"`. Returns whether the value changed.
pub fn set_sandbox_mxc(doc: &mut DocumentMut) -> bool {
    let root = doc.as_table_mut();
    let windows = table_mut(root, "windows");
    let already = windows
        .get("sandbox")
        .and_then(|item| item.as_str())
        == Some(MXC_SANDBOX);
    windows["sandbox"] = value(MXC_SANDBOX);
    !already
}

/// Current `[windows] sandbox` value, if the config sets one.
pub fn sandbox_mode(config_path: &Path) -> Option<String> {
    let raw = std::fs::read_to_string(config_path).ok()?;
    let doc = raw.parse::<DocumentMut>().ok()?;
    doc.get("windows")
        .and_then(|item| item.as_table())
        .and_then(|table| table.get("sandbox"))
        .and_then(|item| item.as_str())
        .map(str::to_string)
}

pub fn sandbox_is_mxc(config_path: &Path) -> bool {
    sandbox_mode(config_path).as_deref() == Some(MXC_SANDBOX)
}

/// Apply model/provider settings to a profile's `config.toml`.
pub fn apply_profile_config(
    config_path: &Path,
    provider: &ProviderConfig,
    auth: AuthMode,
    fix_sandbox_mxc: bool,
) -> Result<()> {
    let mut doc = read_optional_document(config_path)?;

    let model = if provider.model.trim().is_empty() {
        crate::model::DEFAULT_MODEL
    } else {
        provider.model.trim()
    };
    let reasoning = if provider.reasoning_effort.trim().is_empty() {
        crate::model::DEFAULT_REASONING
    } else {
        provider.reasoning_effort.trim()
    };
    doc["model"] = value(model);
    doc["model_reasoning_effort"] = value(reasoning);

    match auth {
        AuthMode::ChatGptAccount => {
            doc["model_provider"] = value("openai");
        }
        AuthMode::ApiKey => match provider.kind {
            ProviderKind::CustomResponses => {
                let slug = provider.provider_id();
                doc["model_provider"] = value(slug.as_str());
                let root = doc.as_table_mut();
                let providers = table_mut(root, "model_providers");
                let mut table = Table::new();
                table["name"] = value(provider.name.trim());
                table["base_url"] = value(provider.base_url.trim());
                table["env_key"] = value(provider.effective_env_key());
                table["wire_api"] = value("responses");
                providers[slug.as_str()] = Item::Table(table);
            }
            ProviderKind::OfficialOpenAiApi | ProviderKind::OfficialChatGpt => {
                doc["model_provider"] = value("openai");
            }
        },
    }

    if fix_sandbox_mxc {
        set_sandbox_mxc(&mut doc);
    }

    write_document(config_path, &doc)
}

pub fn repair_sandbox(config_path: &Path) -> Result<()> {
    let mut doc = read_optional_document(config_path)?;
    set_sandbox_mxc(&mut doc);
    write_document(config_path, &doc)
}

/// Read current `model` / `model_reasoning_effort` from a config file.
pub fn read_model_defaults(config_path: &Path) -> (Option<String>, Option<String>) {
    let Ok(raw) = std::fs::read_to_string(config_path) else {
        return (None, None);
    };
    let Ok(doc) = raw.parse::<DocumentMut>() else {
        return (None, None);
    };
    let model = doc
        .get("model")
        .and_then(|item| item.as_str())
        .map(str::to_string);
    let reasoning = doc
        .get("model_reasoning_effort")
        .and_then(|item| item.as_str())
        .map(str::to_string);
    (model, reasoning)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{ProviderConfig, ProviderKind};

    fn temp_config(name: &str, base: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "cp-config-{}-{}-{}",
            name,
            std::process::id(),
            crate::paths::now_millis()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        if !base.is_empty() {
            std::fs::write(&path, base).unwrap();
        }
        path
    }

    const BASE: &str = r#"model = "gpt-5.2"
model_reasoning_effort = "medium"
personality = "pragmatic"

[plugins."github@openai-curated"]
enabled = true

[windows]
sandbox = "elevated"

[desktop]
foo = "bar"
"#;

    #[test]
    fn applies_custom_provider_preserving_other_sections() {
        let path = temp_config("custom", BASE);
        let provider = ProviderConfig {
            kind: ProviderKind::CustomResponses,
            name: "My Proxy".into(),
            base_url: "https://proxy.example/v1".into(),
            env_key: "OPENAI_API_KEY".into(),
            model: "gpt-5.2".into(),
            reasoning_effort: "high".into(),
        };
        apply_profile_config(&path, &provider, AuthMode::ApiKey, true).unwrap();
        let raw = std::fs::read_to_string(&path).unwrap();
        let parsed: toml_edit::DocumentMut = raw.parse().unwrap();
        assert_eq!(parsed.get("model_provider").and_then(|i| i.as_str()), Some("my-proxy"));
        assert_eq!(parsed.get("model").and_then(|i| i.as_str()), Some("gpt-5.2"));
        assert_eq!(
            parsed.get("model_reasoning_effort").and_then(|i| i.as_str()),
            Some("high")
        );
        // root scalars must remain root scalars after round-tripping
        let reparsed = raw.parse::<toml_edit::DocumentMut>().unwrap();
        assert_eq!(
            reparsed["model_reasoning_effort"].as_str(),
            Some("high"),
            "root value must not leak into a later table:\n{raw}"
        );
        assert_eq!(
            reparsed["windows"]["sandbox"].as_str(),
            Some("mxc"),
            "sandbox should be set to mxc"
        );
        assert_eq!(
            reparsed["plugins"]["github@openai-curated"]["enabled"].as_bool(),
            Some(true)
        );
        assert_eq!(reparsed["desktop"]["foo"].as_str(), Some("bar"));
        let provider_table = reparsed["model_providers"]["my-proxy"].as_table().unwrap();
        assert_eq!(provider_table.get("base_url").and_then(|i| i.as_str()), Some("https://proxy.example/v1"));
        assert_eq!(provider_table.get("wire_api").and_then(|i| i.as_str()), Some("responses"));
        assert!(path.with_file_name("config.toml.bak").exists());
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn chatgpt_account_uses_openai_and_mxc() {
        let path = temp_config("account", BASE);
        let provider = ProviderConfig::default_chatgpt();
        apply_profile_config(&path, &provider, AuthMode::ChatGptAccount, true).unwrap();
        let raw = std::fs::read_to_string(&path).unwrap();
        let parsed = raw.parse::<toml_edit::DocumentMut>().unwrap();
        assert_eq!(parsed.get("model_provider").and_then(|i| i.as_str()), Some("openai"));
        assert_eq!(parsed["windows"]["sandbox"].as_str(), Some("mxc"));
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn empty_config_gets_created() {
        let path = temp_config("fresh", "");
        let provider = ProviderConfig::default_chatgpt();
        apply_profile_config(&path, &provider, AuthMode::ChatGptAccount, true).unwrap();
        let raw = std::fs::read_to_string(&path).unwrap();
        let parsed = raw.parse::<toml_edit::DocumentMut>().unwrap();
        assert_eq!(parsed["model"].as_str(), Some("gpt-5.2"));
        assert_eq!(parsed["windows"]["sandbox"].as_str(), Some("mxc"));
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }
}
