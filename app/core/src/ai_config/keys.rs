//! Where the user's API keys are kept: Windows Credential Manager, one entry per feature and
//! address (`Whisper/ai/<feature>/<origin>`, contract K1). Nothing here hands a key to the settings,
//! the database, a log or the web view.

use super::AiFeature;
use std::collections::BTreeMap;
use std::sync::Mutex;
use whisper_ai::providers::ApiKey;

/// The store failed. It says nothing of the entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StoreFailed;

pub trait KeyStore: Send + Sync {
    /// The key saved for `feature` at `origin` (`scheme://host:port`).
    fn get(&self, feature: AiFeature, origin: &str) -> Result<Option<ApiKey>, StoreFailed>;
    fn set(&self, feature: AiFeature, origin: &str, key: &ApiKey) -> Result<(), StoreFailed>;
    /// Removes the key of `feature` at `origin`, if there is one.
    fn remove(&self, feature: AiFeature, origin: &str) -> Result<(), StoreFailed>;
    /// Removes every key of `feature`, whatever its address.
    fn clear(&self, feature: AiFeature) -> Result<(), StoreFailed>;
}

/// Keys in memory: tests and the desktop suite's copy of the app, which never touch the user's.
#[derive(Default)]
pub struct MemoryKeys(Mutex<BTreeMap<(AiFeature, String), ApiKey>>);

impl MemoryKeys {
    fn keys(&self) -> std::sync::MutexGuard<'_, BTreeMap<(AiFeature, String), ApiKey>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    #[cfg(test)]
    pub fn count(&self) -> usize {
        self.keys().len()
    }
}

impl KeyStore for MemoryKeys {
    fn get(&self, feature: AiFeature, origin: &str) -> Result<Option<ApiKey>, StoreFailed> {
        Ok(self.keys().get(&(feature, origin.to_string())).cloned())
    }
    fn set(&self, feature: AiFeature, origin: &str, key: &ApiKey) -> Result<(), StoreFailed> {
        self.keys().insert((feature, origin.into()), key.clone());
        Ok(())
    }
    fn remove(&self, feature: AiFeature, origin: &str) -> Result<(), StoreFailed> {
        self.keys().remove(&(feature, origin.to_string()));
        Ok(())
    }
    fn clear(&self, feature: AiFeature) -> Result<(), StoreFailed> {
        self.keys().retain(|(f, _), _| *f != feature);
        Ok(())
    }
}

/// The app's store. A test process gets `MemoryKeys`, so no test can reach the user's entries.
pub fn app_store() -> std::sync::Arc<dyn KeyStore> {
    #[cfg(windows)]
    if !cfg!(test) && !crate::is_test_instance() {
        return std::sync::Arc::new(windows_store::CredentialManager);
    }
    std::sync::Arc::new(MemoryKeys::default())
}

/// The name of the entry for `feature` at `origin`: the one place a credential's name is built.
#[cfg(any(windows, test))]
fn entry(feature: AiFeature, origin: &str) -> String {
    entry_as(crate::trial::is_trial(), feature, origin)
}

/// A trial copy's entries are its own: it never reads, replaces or clears the installed app's.
#[cfg(any(windows, test))]
fn entry_as(trial: bool, feature: AiFeature, origin: &str) -> String {
    let prefix = if trial { "Whisper-trial" } else { "Whisper" };
    format!("{prefix}/ai/{}/{origin}", feature.id())
}

#[cfg(windows)]
mod windows_store {
    use super::{entry, ApiKey, KeyStore, StoreFailed};
    use crate::ai_config::AiFeature;
    use windows::core::{HRESULT, PCWSTR, PWSTR};
    use windows::Win32::Foundation::ERROR_NOT_FOUND;
    use windows::Win32::Security::Credentials::{
        CredDeleteW, CredEnumerateW, CredFree, CredReadW, CredWriteW, CREDENTIALW,
        CRED_ENUMERATE_FLAGS, CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC,
    };

    pub struct CredentialManager;

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain([0]).collect()
    }

    fn missing(e: &windows::core::Error) -> bool {
        e.code() == HRESULT::from_win32(ERROR_NOT_FOUND.0)
    }

    impl KeyStore for CredentialManager {
        fn get(&self, feature: AiFeature, origin: &str) -> Result<Option<ApiKey>, StoreFailed> {
            let name = wide(&entry(feature, origin));
            let mut found: *mut CREDENTIALW = std::ptr::null_mut();
            // SAFETY: `name` is nul-terminated and outlives the call; `found` is written only on
            // success, read within its stated size, and freed once.
            unsafe {
                match CredReadW(PCWSTR(name.as_ptr()), CRED_TYPE_GENERIC, None, &mut found) {
                    Err(e) if missing(&e) => return Ok(None),
                    Err(_) => return Err(StoreFailed),
                    Ok(()) => {}
                }
                let c = &*found;
                // The address is in the user-name field too: a renamed entry is not used.
                let same = !c.UserName.is_null()
                    && c.UserName.to_string().is_ok_and(|user| user == origin);
                let key = (same && !c.CredentialBlob.is_null())
                    .then(|| {
                        let size = c.CredentialBlobSize as usize;
                        std::slice::from_raw_parts(c.CredentialBlob, size)
                    })
                    .and_then(|bytes| ApiKey::new(std::str::from_utf8(bytes).ok()?));
                CredFree(found.cast());
                Ok(key)
            }
        }

        fn set(&self, feature: AiFeature, origin: &str, key: &ApiKey) -> Result<(), StoreFailed> {
            let mut name = wide(&entry(feature, origin));
            let mut user = wide(origin);
            let mut secret = key.expose().as_bytes().to_vec();
            let credential = CREDENTIALW {
                Type: CRED_TYPE_GENERIC,
                TargetName: PWSTR(name.as_mut_ptr()),
                UserName: PWSTR(user.as_mut_ptr()),
                CredentialBlobSize: secret.len() as u32,
                CredentialBlob: secret.as_mut_ptr(),
                Persist: CRED_PERSIST_LOCAL_MACHINE,
                ..Default::default()
            };
            // SAFETY: every pointer is to a live local buffer; Windows copies them.
            unsafe { CredWriteW(&credential, 0) }.map_err(|_| StoreFailed)
        }

        fn remove(&self, feature: AiFeature, origin: &str) -> Result<(), StoreFailed> {
            let name = wide(&entry(feature, origin));
            // SAFETY: `name` is nul-terminated and outlives the call.
            match unsafe { CredDeleteW(PCWSTR(name.as_ptr()), CRED_TYPE_GENERIC, None) } {
                Err(e) if !missing(&e) => Err(StoreFailed),
                _ => Ok(()),
            }
        }

        fn clear(&self, feature: AiFeature) -> Result<(), StoreFailed> {
            let filter = wide(&entry(feature, "*"));
            let (mut count, mut found) = (0u32, std::ptr::null_mut::<*mut CREDENTIALW>());
            // SAFETY: on success `found` holds `count` valid entries until `CredFree`; each name is
            // nul-terminated.
            unsafe {
                let flags = Some(CRED_ENUMERATE_FLAGS(0));
                match CredEnumerateW(PCWSTR(filter.as_ptr()), flags, &mut count, &mut found) {
                    Err(e) if missing(&e) => return Ok(()),
                    Err(_) => return Err(StoreFailed),
                    Ok(()) => {}
                }
                let mut failed = false;
                for c in std::slice::from_raw_parts(found, count as usize) {
                    let name = PCWSTR((**c).TargetName.0);
                    failed |= CredDeleteW(name, CRED_TYPE_GENERIC, None).is_err();
                }
                CredFree(found.cast());
                if failed {
                    Err(StoreFailed)
                } else {
                    Ok(())
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_entry_names_its_feature_and_address() {
        let name = entry_as(
            false,
            AiFeature::MeetingSummary,
            "https://api.openai.com:443",
        );
        assert_eq!(
            name,
            "Whisper/ai/meeting_summary/https://api.openai.com:443"
        );
        // Clearing one feature's entries can't match another's: no id is a start of another's.
        for a in AiFeature::ALL {
            for b in AiFeature::ALL {
                let own = entry(a, "");
                assert_eq!(entry(b, "x").starts_with(&own), a == b);
            }
        }
    }

    #[cfg(feature = "trial")]
    #[test]
    fn a_trial_builds_credential_names_are_its_own() {
        for feature in AiFeature::ALL {
            let name = entry(feature, "https://api.anthropic.com:443");
            assert!(name.starts_with("Whisper-trial/ai/"), "{name}");
        }
    }

    /// Trial mode: its names are never the installed app's, and clearing a feature (a `*` filter)
    /// in one can't match an entry of the other.
    #[test]
    fn a_trial_copys_entries_and_clears_never_match_the_installed_ones() {
        for a in AiFeature::ALL {
            let origin = "https://api.openai.com:443";
            let (mine, real) = (entry_as(true, a, origin), entry_as(false, a, origin));
            assert!(!mine.starts_with(&entry_as(false, a, "")), "{mine}");
            assert!(!real.starts_with(&entry_as(true, a, "")), "{real}");
        }
    }
}
