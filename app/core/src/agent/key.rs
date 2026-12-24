//! The user's Anthropic key, read again at each sidecar start (the CoS's ruling with
//! vc-t6-24-L1): a key the user sets or changes with `setx` (the user-level value in
//! HKCU\Environment) takes effect at the agent's next start, without restarting Whisper. A running
//! process's own environment never changes after it starts, so that is only the fallback.
//!
//! The key is only ever read: never written, never put in a file, never logged. The log says only
//! whether one is present.

use std::sync::Arc;

/// The variable holding the user's Anthropic key. It is named in this file and nowhere else, and
/// only `read` reads it (a test checks), so every read goes past the trial check there.
pub const KEY_VAR: &str = "WHISPER_ANTHROPIC_API_KEY";

/// The only names a test may read from the real registry (VB's L3 test): never the real key's.
pub(crate) const TEST_PREFIX: &str = "WHISPER_TEST_KEY_";

/// Where the key may be set: the user-level environment (HKCU\Environment) and this process's own.
/// Tests use a fake one and never touch the real registry (the room's test process may be
/// redirected for HKCU).
pub trait KeySource: Send + Sync {
    /// The user-level value of `name`, as `setx` writes it; `None` if it isn't set or can't be read.
    fn user_env(&self, name: &str) -> Option<String>;
    /// This process's value of `name`.
    fn process_env(&self, name: &str) -> Option<String>;
}

/// The real places: the registry and the process environment.
struct SystemKeys;

impl KeySource for SystemKeys {
    #[cfg(windows)]
    fn user_env(&self, name: &str) -> Option<String> {
        use winreg::enums::{HKEY_CURRENT_USER, KEY_READ};
        // Tests never read the real key or anything else from the registry: unit tests (a fake
        // `KeySource` where it matters) and the desktop suite's copy of the app (rule 7) see only
        // their own process env. The one exception is a test-only name (VB's L3 test).
        if (cfg!(test) || crate::is_test_instance()) && !name.starts_with(TEST_PREFIX) {
            return None;
        }
        winreg::RegKey::predef(HKEY_CURRENT_USER)
            .open_subkey_with_flags("Environment", KEY_READ)
            .ok()?
            .get_value::<String, _>(name)
            .ok()
    }

    #[cfg(not(windows))]
    fn user_env(&self, _name: &str) -> Option<String> {
        None
    }

    fn process_env(&self, name: &str) -> Option<String> {
        std::env::var(name).ok()
    }
}

/// Where this process reads the key: the real places. `read` still says no in a trial copy.
pub(crate) fn system() -> Arc<dyn KeySource> {
    Arc::new(SystemKeys)
}

/// The key in `name` now (`KEY_VAR` outside tests): the user-level value, else the process's; an
/// empty or blank value counts as not set. Surrounding spaces are dropped (a key never has them).
/// A trial copy has no key of this PC's: neither place is asked.
pub fn read(source: &dyn KeySource, name: &str) -> Option<String> {
    if crate::trial::is_trial() {
        return None;
    }
    let set = |v: Option<String>| v.map(|k| k.trim().to_string()).filter(|k| !k.is_empty());
    set(source.user_env(name)).or_else(|| set(source.process_env(name)))
}

/// The log line for a start: whether a key is present, and nothing of the key.
pub fn presence_line(key: Option<&str>) -> &'static str {
    if key.is_some() {
        "agent: key present: yes"
    } else {
        "agent: key present: no"
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::Mutex;

    /// A fake registry and process environment; `user` can change between reads.
    #[derive(Default)]
    pub(crate) struct FakeKeys {
        pub user: Mutex<Option<String>>,
        pub process: Option<String>,
    }

    impl KeySource for FakeKeys {
        fn user_env(&self, name: &str) -> Option<String> {
            assert_eq!(name, KEY_VAR);
            self.user.lock().unwrap().clone()
        }
        fn process_env(&self, name: &str) -> Option<String> {
            assert_eq!(name, KEY_VAR);
            self.process.clone()
        }
    }

    #[test]
    fn the_user_level_key_wins_and_a_new_one_is_read_next_time() {
        let keys = FakeKeys {
            user: Mutex::new(Some("sk-ant-test-old".into())),
            process: Some("sk-ant-test-process".into()),
        };
        assert_eq!(read(&keys, KEY_VAR).as_deref(), Some("sk-ant-test-old"));
        *keys.user.lock().unwrap() = Some("sk-ant-test-new".into());
        assert_eq!(read(&keys, KEY_VAR).as_deref(), Some("sk-ant-test-new"));
    }

    #[test]
    fn absent_or_empty_falls_back_to_the_process_env() {
        let mut keys = FakeKeys {
            user: Mutex::new(None),
            process: Some("sk-ant-test-process".into()),
        };
        assert_eq!(read(&keys, KEY_VAR).as_deref(), Some("sk-ant-test-process"));
        for empty in ["", "   "] {
            *keys.user.lock().unwrap() = Some(empty.into());
            assert_eq!(
                read(&keys, KEY_VAR).as_deref(),
                Some("sk-ant-test-process"),
                "{empty:?}"
            );
        }
        keys.process = Some(" ".into());
        assert_eq!(read(&keys, KEY_VAR), None, "blank everywhere is no key");
        keys.process = None;
        assert_eq!(read(&keys, KEY_VAR), None);
        *keys.user.lock().unwrap() = Some("  sk-ant-test-spaced \r\n".into());
        assert_eq!(read(&keys, KEY_VAR).as_deref(), Some("sk-ant-test-spaced"));
    }

    /// The CoS: the room's tests must never read the real registry.
    #[test]
    fn tests_never_read_the_real_registry() {
        assert_eq!(SystemKeys.user_env(KEY_VAR), None);
        assert_eq!(SystemKeys.user_env("PATH"), None);
    }

    #[test]
    fn the_log_says_only_whether_a_key_is_present() {
        assert_eq!(
            presence_line(Some("sk-ant-test-secret")),
            "agent: key present: yes"
        );
        assert_eq!(presence_line(None), "agent: key present: no");
        assert!(!presence_line(Some("sk-ant-test-secret")).contains("sk-"));
    }
}
