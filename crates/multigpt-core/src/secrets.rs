use std::collections::BTreeMap;
use std::path::Path;

use base64::Engine as _;
use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};

/// API keys, encrypted at rest with Windows DPAPI (per-user scope).
/// The file only stores base64 ciphertext, never plaintext keys.
#[derive(Serialize, Deserialize, Default, Debug, Clone)]
pub struct SecretFile {
    entries: BTreeMap<String, String>,
}

impl SecretFile {
    pub fn load(path: &Path) -> Result<Self> {
        crate::ops::read_json_or_default(path)
    }

    pub fn has(&self, profile_id: &str) -> bool {
        self.entries.contains_key(profile_id)
    }

    pub fn get(&self, profile_id: &str) -> Option<String> {
        let encoded = self.entries.get(profile_id)?;
        let blob = base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .ok()?;
        let plain = unprotect(&blob).ok()?;
        String::from_utf8(plain).ok()
    }

    pub fn set(&mut self, path: &Path, profile_id: &str, secret: &str) -> Result<()> {
        let blob = protect(secret.as_bytes())?;
        let mut next = self.clone();
        next.entries.insert(
            profile_id.to_string(),
            base64::engine::general_purpose::STANDARD.encode(blob),
        );
        next.save(path)?;
        *self = next;
        Ok(())
    }

    pub fn remove(&mut self, path: &Path, profile_id: &str) -> Result<()> {
        let mut next = self.clone();
        if next.entries.remove(profile_id).is_some() {
            next.save(path)?;
            *self = next;
        }
        Ok(())
    }

    pub(crate) fn save(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let tmp = path.with_extension("dat.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(&tmp, path)?;
        Ok(())
    }
}

#[cfg(windows)]
fn protect(data: &[u8]) -> Result<Vec<u8>> {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{CryptProtectData, CRYPT_INTEGER_BLOB};

    let input = CRYPT_INTEGER_BLOB {
        cbData: data.len() as u32,
        pbData: data.as_ptr() as *mut u8,
    };
    let mut output = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: std::ptr::null_mut(),
    };
    let ok = unsafe {
        CryptProtectData(
            &input,
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            0,
            &mut output,
        )
    };
    if ok == 0 {
        return Err(Error::msg("Windows DPAPI encryption failed"));
    }
    let result = unsafe { std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec() };
    unsafe {
        LocalFree(output.pbData as _);
    }
    Ok(result)
}

#[cfg(windows)]
fn unprotect(data: &[u8]) -> Result<Vec<u8>> {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{CryptUnprotectData, CRYPT_INTEGER_BLOB};

    let input = CRYPT_INTEGER_BLOB {
        cbData: data.len() as u32,
        pbData: data.as_ptr() as *mut u8,
    };
    let mut output = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: std::ptr::null_mut(),
    };
    let ok = unsafe {
        CryptUnprotectData(
            &input,
            std::ptr::null_mut(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            0,
            &mut output,
        )
    };
    if ok == 0 {
        return Err(Error::msg("Windows DPAPI decryption failed"));
    }
    let result = unsafe { std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec() };
    unsafe {
        LocalFree(output.pbData as _);
    }
    Ok(result)
}

#[cfg(not(windows))]
fn protect(_data: &[u8]) -> Result<Vec<u8>> {
    Err(Error::msg(
        "API key encryption currently requires Windows (DPAPI)",
    ))
}

#[cfg(not(windows))]
fn unprotect(_data: &[u8]) -> Result<Vec<u8>> {
    Err(Error::msg(
        "API key decryption currently requires Windows (DPAPI)",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_roundtrip() {
        let dir = std::env::temp_dir().join(format!("cp-secrets-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("secrets.dat");
        let mut secrets = SecretFile::default();
        secrets.set(&path, "demo", "sk-test-123").unwrap();
        let invalid = path.join("not-a-directory");
        assert!(secrets.remove(&invalid, "demo").is_err());
        assert!(secrets.has("demo"));
        assert!(secrets.set(&invalid, "other", "test").is_err());
        assert!(!secrets.has("other"));
        let raw = std::fs::read_to_string(&path).unwrap();
        assert!(!raw.contains("sk-test-123"), "key must not be stored in plaintext");
        let reloaded = SecretFile::load(&path).unwrap();
        assert_eq!(reloaded.get("demo").as_deref(), Some("sk-test-123"));
        assert!(!reloaded.has("other"));
        let mut reloaded = reloaded;
        reloaded.remove(&path, "demo").unwrap();
        assert!(reloaded.get("demo").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
