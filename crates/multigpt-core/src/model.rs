use serde::{Deserialize, Serialize};

pub const DEFAULT_MODEL: &str = "gpt-5.2";
pub const DEFAULT_REASONING: &str = "medium";
pub const DEFAULT_ENV_KEY: &str = "OPENAI_API_KEY";
pub const DEFAULT_COLOR: &str = "#6C5CE7";
pub const OFFICIAL_OPENAI_BASE_URL: &str = "https://api.openai.com/v1";

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AuthMode {
    ChatGptAccount,
    ApiKey,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ProviderKind {
    OfficialChatGpt,
    OfficialOpenAiApi,
    CustomResponses,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct ProviderConfig {
    pub kind: ProviderKind,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub base_url: String,
    #[serde(default = "default_env_key")]
    pub env_key: String,
    #[serde(default = "default_model")]
    pub model: String,
    #[serde(default = "default_reasoning")]
    pub reasoning_effort: String,
}

impl ProviderConfig {
    pub fn default_chatgpt() -> Self {
        Self {
            kind: ProviderKind::OfficialChatGpt,
            name: "ChatGPT Account".into(),
            base_url: String::new(),
            env_key: DEFAULT_ENV_KEY.into(),
            model: DEFAULT_MODEL.into(),
            reasoning_effort: DEFAULT_REASONING.into(),
        }
    }

    pub fn default_openai_api() -> Self {
        Self {
            kind: ProviderKind::OfficialOpenAiApi,
            name: "OpenAI API".into(),
            base_url: OFFICIAL_OPENAI_BASE_URL.into(),
            env_key: DEFAULT_ENV_KEY.into(),
            model: DEFAULT_MODEL.into(),
            reasoning_effort: DEFAULT_REASONING.into(),
        }
    }

    /// Effective env var name; never allow an empty value.
    pub fn effective_env_key(&self) -> String {
        let key = self.env_key.trim();
        if key.is_empty() {
            DEFAULT_ENV_KEY.into()
        } else {
            key.to_string()
        }
    }

    /// Identifier used for `[model_providers.<id>]`.
    pub fn provider_id(&self) -> String {
        let slug = crate::paths::slugify(&self.name);
        let slug = if slug.is_empty() { "custom".to_string() } else { slug };
        if slug == "openai" {
            "custom".into()
        } else {
            slug
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Profile {
    #[serde(default)]
    pub group: String,
    #[serde(default)]
    pub activations: u64,
    pub id: String,
    pub name: String,
    #[serde(default = "default_color")]
    pub color: String,
    pub auth_mode: AuthMode,
    pub provider: ProviderConfig,
    pub codex_home: String,
    pub user_data_dir: String,
    #[serde(default)]
    pub launcher_path: String,
    #[serde(default)]
    pub app_path: Option<String>,
    #[serde(default)]
    pub last_launched_at: Option<String>,
    #[serde(default)]
    pub last_pid: Option<u32>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct ProfilesFile {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    pub profiles: Vec<Profile>,
}

fn default_schema_version() -> u32 {
    1
}

fn default_model() -> String {
    DEFAULT_MODEL.into()
}
fn default_reasoning() -> String {
    DEFAULT_REASONING.into()
}
fn default_env_key() -> String {
    DEFAULT_ENV_KEY.into()
}
fn default_color() -> String {
    DEFAULT_COLOR.into()
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Settings {
    /// Optional manual path to the Codex / ChatGPT desktop executable or its app directory.
    #[serde(default)]
    pub app_path_override: Option<String>,
}

/// Input from the UI when creating or updating a profile.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct ProfileInput {
    #[serde(default)]
    pub group: String,
    #[serde(default)]
    pub id: Option<String>,
    pub name: String,
    #[serde(default)]
    pub color: String,
    pub auth_mode: AuthMode,
    pub provider_kind: ProviderKind,
    #[serde(default)]
    pub provider_name: String,
    #[serde(default)]
    pub base_url: String,
    #[serde(default)]
    pub env_key: String,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub reasoning_effort: String,
    /// New API key; `None`/empty keeps the stored key on update.
    #[serde(default)]
    pub api_key: Option<String>,
    #[serde(default)]
    pub inherit_resources: bool,
    #[serde(default = "default_true")]
    pub fix_sandbox_mxc: bool,
    /// Optional per-profile executable path override (preserved from imports).
    #[serde(default)]
    pub app_path: Option<String>,
}

fn default_true() -> bool {
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enum_wire_names_match_the_ui() {
        assert_eq!(serde_json::to_string(&AuthMode::ChatGptAccount).unwrap(), "\"chat_gpt_account\"");
        assert_eq!(serde_json::to_string(&AuthMode::ApiKey).unwrap(), "\"api_key\"");
        assert_eq!(serde_json::to_string(&ProviderKind::OfficialChatGpt).unwrap(), "\"official_chat_gpt\"");
        assert_eq!(serde_json::to_string(&ProviderKind::OfficialOpenAiApi).unwrap(), "\"official_open_ai_api\"");
        assert_eq!(serde_json::to_string(&ProviderKind::CustomResponses).unwrap(), "\"custom_responses\"");
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct AccountIdentity {
    pub email: String,
    #[serde(default)]
    pub plan: Option<String>,
    #[serde(default)]
    pub account_id: Option<String>,
    #[serde(default)]
    pub user_id: Option<String>,
    #[serde(default)]
    pub last_refresh: Option<String>,
    #[serde(default)]
    pub access_expires_at: Option<i64>,
}

#[derive(Serialize, Clone, Debug)]
pub struct ProfileView {
    pub profile: Profile,
    pub running: bool,
    pub pids: Vec<u32>,
    pub identity: Option<AccountIdentity>,
    pub sandbox_ok: bool,
    pub sandbox_mode: Option<String>,
    pub has_api_key: bool,
    pub config_exists: bool,
}

#[derive(Serialize, Clone, Debug)]
pub struct Detection {
    pub app_path: Option<String>,
    /// `store`, `override`, `manager`, `candidate` or `not_found`
    pub origin: String,
    pub detail: Option<String>,
}

#[derive(Serialize, Clone, Debug)]
pub struct ManagerImportInfo {
    pub available: bool,
    pub pending: u32,
}

#[derive(Serialize, Clone, Debug)]
pub struct UiState {
    pub profiles: Vec<ProfileView>,
    pub settings: Settings,
    pub detection: Detection,
    pub manager_import: ManagerImportInfo,
    pub data_dir: String,
    pub default_codex_home: String,
    pub version: String,
}
