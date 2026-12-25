//! Where the user's agent choice sends it (AI choice contract, "Agent"): what the sidecar is told,
//! and which key it gets. The sidecar reads these in ai/agent/src/provider.ts.
//!
//! Every start goes through `ai_config::agent_start` and then `plan`: a choice that is off, not yet
//! read, unconfirmed or unfinished starts nothing, and nothing but today's agent or the Anthropic
//! choice ever reaches Anthropic.

use crate::ai_config::{AiApi, AiChoice, AiError, AiErrorCode, AiSource};
use whisper_ai::providers::ApiKey;

pub const OFF: &str = "The agent is off. Choose a model for it in Settings, AI models.";
pub const UNCONFIRMED: &str = "The agent's model needs your yes. Open Settings, AI models.";
/// Shown only until the choices are read (`ai_config` then tells, and the start is tried again),
/// or for as long as whisper.db can't be opened.
pub const NOT_READY: &str =
    "Tellwright hasn't read your AI choice yet. If this message stays, restart Tellwright.";
pub const INCOMPLETE: &str = "Choose a server and a model for the agent in Settings, AI models.";
pub const NO_KEY: &str = "The agent needs your API key. Add it in Settings, AI models.";
pub const BAD_ADDRESS: &str =
    "The agent's server address can't be used. Check Settings, AI models.";
pub const KEY_STORE: &str = "The agent's API key couldn't be read from Windows.";

/// The choice `ai_config::agent_start` gave and the key for its address, or why none may start.
pub type Running = Result<(AiChoice, Option<String>), &'static str>;

/// Why `ai_config` won't start the agent, in the user's words.
pub fn refusal(code: AiErrorCode) -> &'static str {
    match code {
        AiErrorCode::Unsupported => OFF,
        AiErrorCode::NotConfirmed => UNCONFIRMED,
        AiErrorCode::NotReady => NOT_READY,
        AiErrorCode::NoKey => NO_KEY,
        AiErrorCode::BadAddress | AiErrorCode::InsecureAddress => BAD_ADDRESS,
        AiErrorCode::KeyStore => KEY_STORE,
        _ => INCOMPLETE,
    }
}

/// What one sidecar is started with. No `Debug`: it holds the key.
#[derive(PartialEq)]
pub struct Start {
    pub key: Option<String>,
    pub vars: Vec<(String, String)>,
}

/// What `ai_config::agent_start` answered, as `plan` takes it.
pub fn running(answer: Result<(AiChoice, Option<ApiKey>), AiError>) -> Running {
    answer
        .map(|(choice, key)| (choice, key.map(|k| k.expose().to_string())))
        .map_err(|e| refusal(e.code))
}

/// What a sidecar started on `running` gets. `env_key` is the `WHISPER_ANTHROPIC_API_KEY` value,
/// which no other address gets, whoever hands it over.
pub fn plan(running: &Running, env_key: Option<String>) -> Result<Start, &'static str> {
    let (choice, own_key) = running.as_ref().map_err(|why| *why)?;
    if !matches!(choice.source, AiSource::Online | AiSource::LocalServer) {
        return Err(OFF);
    }
    let address = choice.address();
    let target = Target {
        local: choice.source == AiSource::LocalServer,
        anthropic_api: choice.api == AiApi::Anthropic,
        base_url: &address,
        model: &choice.model,
        price: choice
            .price
            .as_ref()
            .map(|p| (p.input_per_mtok, p.output_per_mtok)),
        allow_http: choice.allow_http,
    };
    if address.is_empty() || (!target.is_anthropic() && target.model.is_empty()) {
        return Err(INCOMPLETE);
    }
    let own_key = own_key
        .clone()
        .filter(|k| target.is_anthropic() || env_key.as_ref() != Some(k));
    Ok(Start {
        key: target.key(own_key, env_key),
        vars: target.vars(),
    })
}

/// The agent's saved choice, reduced to what the sidecar needs. `base_url` is the address the
/// requests go to (the choice's own, or its service's); it never holds a key.
pub struct Target<'a> {
    /// The user chose a server of their own.
    pub local: bool,
    pub anthropic_api: bool,
    pub base_url: &'a str,
    /// Empty: today's own model.
    pub model: &'a str,
    /// USD per million tokens, in and out.
    pub price: Option<(f64, f64)>,
    pub allow_http: bool,
}

impl Target<'_> {
    /// Anthropic itself, which the sidecar calls directly. Exactly this address: anything else is
    /// the user's own server, which never sees the `WHISPER_ANTHROPIC_API_KEY` value (K5).
    pub fn is_anthropic(&self) -> bool {
        let url = self.base_url.trim_end_matches('/');
        let url = url.strip_suffix("/v1").unwrap_or(url);
        !self.local && self.anthropic_api && url == "https://api.anthropic.com"
    }

    /// The key the sidecar gets: the one saved for this address, and for Anthropic itself the one
    /// from the environment when none is saved.
    pub fn key(&self, saved: Option<String>, from_env: Option<String>) -> Option<String> {
        saved.or_else(|| from_env.filter(|_| self.is_anthropic()))
    }

    /// The variables beside the sidecar's usual ones; none for today's agent.
    pub fn vars(&self) -> Vec<(String, String)> {
        let mut vars: Vec<(&str, String)> = Vec::new();
        if !self.is_anthropic() {
            let api = if self.anthropic_api {
                "anthropic"
            } else {
                "openai"
            };
            vars.push(("WHISPER_AGENT_API", api.into()));
            vars.push(("WHISPER_AGENT_BASE_URL", self.base_url.into()));
        }
        if !self.model.is_empty() {
            vars.push(("WHISPER_AGENT_MODEL", self.model.into()));
        }
        if !self.is_anthropic() && self.allow_http {
            vars.push(("WHISPER_AGENT_ALLOW_LAN_HTTP", "1".into()));
        }
        if let Some((input, output)) = self.price {
            vars.push(("WHISPER_AGENT_PRICE_IN", input.to_string()));
            vars.push(("WHISPER_AGENT_PRICE_OUT", output.to_string()));
        }
        vars.into_iter().map(|(k, v)| (k.to_string(), v)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn anthropic<'a>(base_url: &'a str, model: &'a str) -> Target<'a> {
        Target {
            local: false,
            anthropic_api: true,
            base_url,
            model,
            price: None,
            allow_http: false,
        }
    }

    fn some(s: &str) -> Option<String> {
        Some(s.to_string())
    }

    fn names(t: &Target) -> Vec<String> {
        t.vars()
            .into_iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect()
    }

    #[test]
    fn todays_agent_adds_nothing_and_keeps_its_key() {
        for url in [
            "https://api.anthropic.com",
            "https://api.anthropic.com/v1",
            "https://api.anthropic.com/v1/",
        ] {
            let t = anthropic(url, "");
            assert!(t.is_anthropic(), "{url}");
            assert!(t.vars().is_empty(), "{url}");
            assert_eq!(t.key(None, some("env")), some("env"), "{url}");
            assert_eq!(t.key(some("saved"), some("env")), some("saved"), "{url}");
            assert_eq!(t.key(None, None), None, "{url}");
        }
    }

    #[test]
    fn a_claude_model_on_anthropic_is_named_with_its_price() {
        let mut t = anthropic("https://api.anthropic.com/v1", "claude-opus-5-5");
        t.price = Some((5.0, 25.0));
        assert_eq!(
            names(&t),
            [
                "WHISPER_AGENT_MODEL=claude-opus-5-5",
                "WHISPER_AGENT_PRICE_IN=5",
                "WHISPER_AGENT_PRICE_OUT=25"
            ]
        );
    }

    #[test]
    fn another_address_gets_the_whole_choice_and_only_its_saved_key() {
        let t = Target {
            local: true,
            anthropic_api: false,
            base_url: "http://nas:11434/v1",
            model: "qwen3:8b",
            price: Some((0.5, 1.5)),
            allow_http: true,
        };
        assert_eq!(
            names(&t),
            [
                "WHISPER_AGENT_API=openai",
                "WHISPER_AGENT_BASE_URL=http://nas:11434/v1",
                "WHISPER_AGENT_MODEL=qwen3:8b",
                "WHISPER_AGENT_ALLOW_LAN_HTTP=1",
                "WHISPER_AGENT_PRICE_IN=0.5",
                "WHISPER_AGENT_PRICE_OUT=1.5"
            ]
        );
        assert_eq!(t.key(some("saved"), some("env")), some("saved"));
        assert_eq!(t.key(None, some("env")), None);
    }

    #[test]
    fn a_messages_server_elsewhere_is_not_anthropic() {
        for url in [
            "",
            "https://openrouter.ai/api/v1",
            "http://api.anthropic.com/v1",
            "https://api.anthropic.com.example.com/v1",
            "https://api.anthropic.com@example.com/v1",
            "https://example.com/https://api.anthropic.com",
            "https://api.anthropic.com:8443/v1",
            "https://api.anthropic.com/v1/v1",
        ] {
            let t = anthropic(url, "m");
            assert!(!t.is_anthropic(), "{url}");
            assert_eq!(t.key(None, some("env")), None, "{url}");
            assert_eq!(names(&t)[0], "WHISPER_AGENT_API=anthropic", "{url}");
        }
        let mut t = anthropic("https://api.anthropic.com/v1", "m");
        t.anthropic_api = false;
        assert!(!t.is_anthropic());
        assert_eq!(t.key(None, some("env")), None);
    }

    const ENV: &str = "sk-ant-test-env";

    fn todays() -> AiChoice {
        crate::ai_config::AiFeature::Agent.default_choice()
    }

    fn own_server() -> AiChoice {
        AiChoice {
            source: AiSource::LocalServer,
            provider: "custom".into(),
            api: AiApi::Openai,
            base_url: "http://127.0.0.1:11434/v1".into(),
            model: "qwen3:8b".into(),
            ..todays()
        }
    }

    fn off() -> AiChoice {
        crate::ai_config::AiFeature::Agent.safe_choice()
    }

    fn may(choice: &AiChoice, key: Option<&str>) -> Running {
        Ok((choice.clone(), key.map(str::to_string)))
    }

    fn refused(running: &Running) -> &'static str {
        plan(running, Some(ENV.into()))
            .err()
            .expect("nothing starts")
    }

    #[test]
    fn todays_agent_starts_with_the_env_key_and_nothing_else() {
        for given in [None, Some(ENV)] {
            let start = plan(&may(&todays(), given), Some(ENV.into())).ok().unwrap();
            assert_eq!(start.key.as_deref(), Some(ENV));
            assert!(start.vars.is_empty());
        }
        let saved = may(&todays(), Some("sk-ant-test-saved"));
        let start = plan(&saved, Some(ENV.into())).ok().unwrap();
        assert_eq!(start.key.as_deref(), Some("sk-ant-test-saved"));
    }

    #[test]
    fn off_refused_and_unfinished_choices_start_nothing() {
        assert_eq!(refused(&may(&off(), None)), OFF);
        assert_eq!(refused(&Err(UNCONFIRMED)), UNCONFIRMED);
        let mut no_model = own_server();
        no_model.model = String::new();
        assert_eq!(refused(&may(&no_model, None)), INCOMPLETE);
        let mut no_address = own_server();
        no_address.api = AiApi::Anthropic;
        no_address.base_url = String::new();
        assert_eq!(refused(&may(&no_address, None)), INCOMPLETE);
    }

    #[test]
    fn a_local_server_gets_its_address_and_never_the_env_key() {
        for api in [AiApi::Openai, AiApi::Anthropic] {
            let mut server = own_server();
            server.api = api;
            // Even if the env key were handed over as this server's.
            for given in [None, Some(ENV)] {
                let start = plan(&may(&server, given), Some(ENV.into())).ok().unwrap();
                assert_eq!(start.key, None);
                assert!(start
                    .vars
                    .contains(&("WHISPER_AGENT_BASE_URL".into(), server.base_url.clone())));
                let env = crate::agent::sidecar::env_for(
                    "p".as_ref(),
                    "r".as_ref(),
                    "t".as_ref(),
                    start.key.as_deref(),
                    "token",
                    None,
                );
                assert!(env.iter().chain(&start.vars).all(|(k, v)| {
                    k != "ANTHROPIC_API_KEY" && !v.contains(ENV) && !v.contains("api.anthropic.com")
                }));
            }
        }
    }

    /// No key is saved: what `ai_config` hands over can only be the env one.
    struct NoKeys;

    impl crate::ai_config::KeyStore for NoKeys {
        fn get(
            &self,
            _: crate::ai_config::AiFeature,
            _: &str,
        ) -> Result<Option<ApiKey>, crate::ai_config::StoreFailed> {
            Ok(None)
        }
        fn set(
            &self,
            _: crate::ai_config::AiFeature,
            _: &str,
            _: &ApiKey,
        ) -> Result<(), crate::ai_config::StoreFailed> {
            Ok(())
        }
        fn remove(
            &self,
            _: crate::ai_config::AiFeature,
            _: &str,
        ) -> Result<(), crate::ai_config::StoreFailed> {
            Ok(())
        }
        fn clear(
            &self,
            _: crate::ai_config::AiFeature,
        ) -> Result<(), crate::ai_config::StoreFailed> {
            Ok(())
        }
    }

    /// The whole way from the saved choice, with the env key set: the real `ai_config`, then `plan`.
    #[test]
    fn the_saved_choice_decides_what_starts() {
        use crate::ai_config::{Ai, AiFeature, AiSettings};
        let start = |saved: Option<AiChoice>| {
            let env = crate::agent::key::tests::FakeKeys {
                user: std::sync::Mutex::new(Some(ENV.into())),
                process: None,
            };
            let ai = Ai::new(std::sync::Arc::new(NoKeys), std::sync::Arc::new(env));
            if let Some(agent) = saved {
                ai.load(AiSettings::from_fn(|f| match f {
                    AiFeature::Agent => agent.clone(),
                    _ => f.default_choice(),
                }));
            }
            plan(&running(ai.agent_start()), Some(ENV.into()))
        };
        // Not read yet, whatever was saved.
        assert_eq!(start(None).err(), Some(NOT_READY));
        assert_eq!(start(Some(off())).err(), Some(OFF));
        let local = start(Some(own_server())).ok().unwrap();
        assert_eq!(local.key, None);
        assert!(local.vars.contains(&(
            "WHISPER_AGENT_BASE_URL".into(),
            "http://127.0.0.1:11434/v1".into()
        )));
        let anthropic = start(Some(todays())).ok().unwrap();
        assert_eq!(anthropic.key.as_deref(), Some(ENV));
        assert!(anthropic.vars.is_empty());
    }
}
