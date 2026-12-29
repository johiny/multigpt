//! Keep Electron windows grouped per MultiGPT profile, including tray restores.
use crate::{ops, paths, process::ProcessIndex, windows::profile_windows, ProfilesFile};
use std::time::Duration;
use windows::Win32::{
    Foundation::HWND,
    Storage::EnhancedStorage::PKEY_AppUserModel_ID,
    System::{
        Com::{
            CoInitializeEx,
            StructuredStorage::{PropVariantChangeType, PROPVARIANT, PVCHF_DEFAULT},
            COINIT_MULTITHREADED,
        },
        Variant::VT_LPWSTR,
    },
    UI::Shell::PropertiesSystem::{IPropertyStore, SHGetPropertyStoreForWindow},
};

fn app_id(profile: &str) -> String {
    // Stable FNV-1a fingerprint keeps account names out of shell metadata.
    let hash = profile.bytes().fold(0xcbf29ce484222325u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x100000001b3)
    });
    format!("MultiGPT.ChatGPT.Profile{hash:016X}")
}

fn assign(hwnd: HWND, id: &str) -> windows::core::Result<String> {
    unsafe {
        let store: IPropertyStore = SHGetPropertyStoreForWindow(hwnd)?;
        let key = &PKEY_AppUserModel_ID;
        let current = store.GetValue(key)?.to_string();
        if current == id {
            return Ok(current);
        }
        let mut value = PROPVARIANT::default();
        PropVariantChangeType(&mut value, &PROPVARIANT::from(id), PVCHF_DEFAULT, VT_LPWSTR)?;
        // Window property stores apply SetValue immediately.
        store.SetValue(key, &value)?;
        Ok(store.GetValue(key)?.to_string())
    }
}

fn sync_windows() -> usize {
    let path = paths::data_dir().join("profiles.json");
    let Ok(data) = ops::read_json_or_default::<ProfilesFile>(&path) else {
        return 0;
    };
    if data.profiles.is_empty() {
        return 0;
    }
    let index = ProcessIndex::scan();
    let mut verified = 0;
    for profile in data.profiles {
        let pids = index.pids(&profile.user_data_dir);
        if pids.is_empty() {
            continue;
        }
        let id = app_id(&profile.id);
        for hwnd in profile_windows(&pids) {
            match assign(HWND(hwnd), &id) {
                Ok(actual) if actual == id => {
                    verified += 1;
                    #[cfg(test)]
                    println!("{hwnd:p} {actual}");
                }
                _ => eprintln!("Could not verify profile window ID"),
            }
        }
    }
    verified
}

pub fn watch_profile_windows() {
    std::thread::spawn(|| {
        if unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_err() {
            return;
        }
        loop {
            sync_windows();
            std::thread::sleep(Duration::from_secs(3));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_ids_are_stable_distinct_and_bounded() {
        assert_eq!(app_id("a"), "MultiGPT.ChatGPT.ProfileAF63DC4C8601EC8C");
        assert_ne!(app_id("a"), app_id("b"));
        let id = app_id(&"perfil con espacios á".repeat(100));
        assert!(id.len() <= 128 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.'));
    }

    #[test]
    #[ignore = "sets and reads back IDs on live MultiGPT windows"]
    fn apply_live_ids() {
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok().unwrap() };
        let count = sync_windows();
        unsafe { windows::Win32::System::Com::CoUninitialize() };
        assert!(count > 0);
    }
}
