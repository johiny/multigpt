use std::path::Path;

use base64::Engine as _;
use serde_json::Value;

use crate::model::AccountIdentity;

/// Read the signed-in account identity from `<codex_home>/auth.json`.
///
/// Only display metadata is extracted from the JWT payload (email, plan, ids);
/// tokens are never copied or exposed.
pub fn read_identity(codex_home: &Path) -> Option<AccountIdentity> {
    let raw = std::fs::read_to_string(codex_home.join("auth.json")).ok()?;
    let root: Value = serde_json::from_str(&raw).ok()?;
    let id_token = root
        .get("tokens")
        .and_then(|t| t.get("id_token"))
        .and_then(|v| v.as_str())?;
    let payload = decode_jwt_payload(id_token)?;
    let auth = payload.get("https://api.openai.com/auth");

    let email = payload
        .get("email")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string();
    if email.is_empty() {
        return None;
    }
    let plan = payload
        .get("chatgpt_plan_type")
        .and_then(|v| v.as_str())
        .map(str::to_string)
        .or_else(|| {
            auth.and_then(|a| a.get("chatgpt_plan_type"))
                .and_then(|v| v.as_str())
                .map(str::to_string)
        });
    let account_id = auth
        .and_then(|a| a.get("chatgpt_account_id"))
        .and_then(|v| v.as_str())
        .map(str::to_string);
    let user_id = auth
        .and_then(|a| a.get("chatgpt_user_id"))
        .and_then(|v| v.as_str())
        .map(str::to_string)
        .or_else(|| {
            payload
                .get("sub")
                .and_then(|v| v.as_str())
                .map(str::to_string)
        });
    let last_refresh = root
        .get("last_refresh")
        .and_then(|v| v.as_str())
        .map(str::to_string);

    // This is advisory only. Codex can refresh an expired access token.
    let access_expires_at = root.pointer("/tokens/access_token")
        .and_then(Value::as_str)
        .and_then(decode_jwt_payload)
        .and_then(|claims| claims.get("exp")?.as_i64());

    Some(AccountIdentity {
        access_expires_at,
        email,
        plan,
        account_id,
        user_id,
        last_refresh,
    })
}

fn decode_jwt_payload(token: &str) -> Option<Value> {
    let mut parts = token.split('.');
    let _header = parts.next()?;
    let payload = parts.next()?;
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(payload)
        .or_else(|_| base64::engine::general_purpose::URL_SAFE.decode(payload))
        .ok()?;
    serde_json::from_slice(&bytes).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_identity_from_auth_json() {
        let dir = std::env::temp_dir().join(format!("cp-identity-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let claims = serde_json::json!({
            "email": "user@example.com",
            "chatgpt_plan_type": "plus",
            "https://api.openai.com/auth": {
                "chatgpt_account_id": "acct-1",
                "chatgpt_user_id": "user-1"
            }
        });
        let payload = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(claims.to_string().as_bytes());
        let token = format!("e30.{payload}.sig");
        let auth = serde_json::json!({
            "last_refresh": "2026-01-01T00:00:00Z",
            "tokens": { "id_token": token, "access_token": "e30.eyJleHAiOjEyM30.sig" }
        });
        std::fs::write(dir.join("auth.json"), auth.to_string()).unwrap();
        let id = read_identity(&dir).expect("identity");
        assert_eq!(id.access_expires_at, Some(123));
        assert_eq!(id.email, "user@example.com");
        assert_eq!(id.plan.as_deref(), Some("plus"));
        assert_eq!(id.account_id.as_deref(), Some("acct-1"));
        assert_eq!(id.user_id.as_deref(), Some("user-1"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
