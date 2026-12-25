//! The rules of the AI choice contract, on a memory key store. No real service, no real key.

use super::keys::MemoryKeys;
use super::*;
use crate::agent::key::tests::FakeKeys;

const HOME: &str = "http://192.168.1.5:11434/v1";

fn new() -> (Ai, Arc<MemoryKeys>) {
    let keys = Arc::new(MemoryKeys::default());
    let ai = Ai::new(keys.clone(), Arc::new(FakeKeys::default()));
    ai.load(AiSettings::default());
    (ai, keys)
}

fn remote(source: AiSource, provider: &str, base_url: &str) -> AiChoice {
    AiChoice {
        source,
        provider: provider.into(),
        base_url: base_url.into(),
        model: "m1".into(),
        ..AiFeature::Writing.default_choice()
    }
}

fn openai() -> AiChoice {
    remote(AiSource::Online, "openai", "")
}

fn save(ai: &Ai, feature: AiFeature, c: &AiChoice, confirmed: bool) -> Result<(), AiError> {
    ai.choose(feature, c, confirmed, |_, _| Ok(()), |_| Ok(()))
}

/// A key typed while the page showed `c`'s own address.
fn set_key(ai: &Ai, feature: AiFeature, c: &AiChoice, key: &str) -> Result<(), AiError> {
    ai.set_key(feature, c, key, &c.address())
}

fn code<T>(r: Result<T, AiError>) -> AiErrorCode {
    r.err().expect("an error").code
}

fn key_at(keys: &MemoryKeys, feature: AiFeature, c: &AiChoice) -> Option<String> {
    let key = keys.get(feature, &c.origin().unwrap()).unwrap();
    key.map(|k| k.expose().to_string())
}

#[test]
fn a_new_user_and_an_old_one_run_as_today() {
    let (ai, _) = new();
    for feature in AiFeature::ALL {
        let c = ai.choice(feature);
        if feature == AiFeature::Agent {
            assert_eq!(
                (c.source, c.provider.as_str()),
                (AiSource::Online, "anthropic")
            );
            assert_eq!((c.api, c.model.as_str()), (AiApi::Anthropic, ""));
            continue;
        }
        assert_eq!(c.source, AiSource::Builtin);
        assert!(ai.endpoint(feature).unwrap().is_none() && ai.ran_on(feature).is_none());
        assert!(ai.text_plan(feature) == TextPlan::BuiltIn);
    }
    let r = Roles::load().unwrap();
    assert_eq!(
        ai.launch(AiFeature::Writing, &r.dictation).unwrap(),
        r.dictation
    );
    let ctx = ai
        .text_context(AiFeature::MeetingSummary, &r.meeting)
        .unwrap();
    assert_eq!(ctx, whisper_ai::meeting::summary::ctx_size().unwrap());
}

#[test]
fn leaving_this_pc_needs_a_yes_once_per_address() {
    let (ai, _) = new();
    let f = AiFeature::Writing;
    assert_eq!(
        code(save(&ai, f, &openai(), false)),
        AiErrorCode::NotConfirmed
    );
    assert_eq!(ai.choice(f).source, AiSource::Builtin, "nothing changed");
    save(&ai, f, &openai(), true).unwrap();
    assert_eq!(ai.ran_on(f).as_deref(), Some("OpenAI"));
    save(&ai, f, &openai(), false).unwrap();
    // Another address, and another feature, ask again.
    let other = remote(AiSource::Online, "custom", "https://ai.example.com/v1");
    assert_eq!(code(save(&ai, f, &other, false)), AiErrorCode::NotConfirmed);
    let summary = AiFeature::MeetingSummary;
    assert_eq!(
        code(save(&ai, summary, &openai(), false)),
        AiErrorCode::NotConfirmed
    );
    // This PC never asks.
    save(&ai, f, &remote(AiSource::LocalServer, "ollama", ""), false).unwrap();
    assert_eq!(ai.ran_on(f), None);
}

#[test]
fn a_yes_that_was_not_saved_changes_nothing() {
    let (ai, _) = new();
    let f = AiFeature::Writing;
    let fails = |_: &str, _: &str| anyhow::bail!("disk full");
    let r = ai.choose(f, &openai(), true, fails, |_| {
        panic!("the choice must not be saved")
    });
    assert_eq!(code(r), AiErrorCode::NotConfirmed);
    let r = ai.choose(
        f,
        &openai(),
        true,
        |_, _| Ok(()),
        |_| Err("disk full".into()),
    );
    assert!(r.is_err());
    assert_eq!(ai.choice(f).source, AiSource::Builtin);
}

#[test]
fn a_loaded_choice_without_a_yes_runs_built_in() {
    let (ai, _) = new();
    let f = AiFeature::Writing;
    let mut saved = AiSettings::default();
    saved.set(f, openai());
    saved.set(
        AiFeature::Agent,
        remote(AiSource::Online, "custom", "https://x.example.com/v1"),
    );
    ai.load(saved);
    assert_eq!(ai.choice(f).source, AiSource::Builtin);
    assert_eq!(ai.choice(AiFeature::Agent).source, AiSource::Off);
    assert!(ai.endpoint(f).unwrap().is_none());
    ai.load_consents(|_| anyhow::bail!("locked"));
    assert_eq!(ai.choice(f).source, AiSource::Builtin);
    // The yes whisper.db kept, as `choose` wrote it.
    ai.load_consents(|k| {
        let yes = k == "ai.consent.writing";
        Ok(yes.then(|| r#"["https://api.openai.com:443"]"#.to_string()))
    });
    assert_eq!(ai.choice(f).source, AiSource::Online);
    assert_eq!(ai.choice(AiFeature::Agent).source, AiSource::Off);
}

#[test]
fn the_pages_allow_http_and_bad_addresses_are_never_believed() {
    let (ai, _) = new();
    let f = AiFeature::Writing;
    let mut home = remote(AiSource::LocalServer, "custom", HOME);
    home.allow_http = true;
    assert_eq!(code(save(&ai, f, &home, false)), AiErrorCode::NotConfirmed);
    for (url, want) in [
        ("http://example.com/v1", AiErrorCode::InsecureAddress),
        ("https://me:pw@example.com/v1", AiErrorCode::BadAddress),
        ("https://example.com/v1?key=1", AiErrorCode::BadAddress),
        ("", AiErrorCode::BadAddress),
    ] {
        let c = remote(AiSource::Online, "custom", url);
        assert_eq!(code(save(&ai, f, &c, true)), want, "{url}");
        assert_eq!(code(ai.models(f, &c)), want, "{url}");
    }
    save(&ai, f, &home, true).unwrap();
    assert!(ai.choice(f).allow_http);
}

/// K1b: a stored key goes over home-network http only after the saved yes.
#[test]
fn list_ai_models_sends_no_key_over_home_http_without_a_yes() {
    let (ai, _) = new();
    let f = AiFeature::Writing;
    let home = remote(AiSource::LocalServer, "custom", HOME);
    set_key(&ai, f, &home, "sk-home").unwrap();
    assert_eq!(code(ai.models(f, &home)), AiErrorCode::NotConfirmed);
    // A yes for another feature or address isn't one for this.
    save(&ai, AiFeature::Rulesheet, &home, true).unwrap();
    save(
        &ai,
        f,
        &remote(AiSource::LocalServer, "custom", "http://192.168.1.6/v1"),
        true,
    )
    .unwrap();
    assert_eq!(code(ai.models(f, &home)), AiErrorCode::NotConfirmed);
    save(&ai, f, &home, true).unwrap();
    assert!(
        ai.endpoint_of(f, &home).unwrap().has_key(),
        "after the yes the key goes"
    );
}

#[test]
fn test_ai_feature_sends_no_key_over_home_http_without_a_yes() {
    let (ai, _) = new();
    let home = remote(AiSource::LocalServer, "custom", HOME);
    for f in [
        AiFeature::Writing,
        AiFeature::MeetingSummary,
        AiFeature::Agent,
    ] {
        set_key(&ai, f, &home, "sk-home").unwrap();
        assert_eq!(code(ai.test(f, &home, None)), AiErrorCode::NotConfirmed);
        save(&ai, f, &home, true).unwrap();
        assert!(ai.endpoint_of(f, &home).unwrap().has_key());
    }
}

/// K1 (v1.2): testing another service, then cancelling, keeps the saved one's key.
#[test]
fn a_key_typed_for_another_service_leaves_the_saved_one() {
    let (ai, keys) = new();
    let f = AiFeature::Writing;
    let groq = remote(AiSource::Online, "groq", "");
    set_key(&ai, f, &openai(), "sk-one").unwrap();
    save(&ai, f, &openai(), true).unwrap();
    // The page types a key for Groq to test it; the user cancels, so no choice is saved.
    set_key(&ai, f, &groq, "sk-two").unwrap();
    assert_eq!(key_at(&keys, f, &openai()).as_deref(), Some("sk-one"));
    assert!(ai.endpoint(f).unwrap().unwrap().0.has_key());
    assert!(ai.info(f, &|_| true).has_key);
    // The same address replaces it.
    set_key(&ai, f, &openai(), "sk-three").unwrap();
    assert_eq!(key_at(&keys, f, &openai()).as_deref(), Some("sk-three"));
}

/// K1c (v1.4): a key typed while the page showed another address is refused, and nothing changes.
#[test]
fn k1c_a_key_typed_for_another_address_is_refused_and_not_stored() {
    let f = AiFeature::Writing;
    let at = |url: &str| remote(AiSource::Online, "custom", url);
    let refused = |choice: &AiChoice, typed_for: &str| {
        let (ai, keys) = new();
        let mut held = Vec::new();
        for had in [None, Some("sk-old")] {
            if let Some(old) = had {
                set_key(&ai, f, choice, old).unwrap();
            }
            let e = ai.set_key(f, choice, "sk-SECRET", typed_for).unwrap_err();
            assert_eq!(e.code, AiErrorCode::BadKey, "{typed_for}");
            let why = "it was typed for another address; type it again";
            assert_eq!(e.detail.as_deref(), Some(why));
            assert_eq!(key_at(&keys, f, choice).as_deref(), had, "{typed_for}");
            held.push(keys.count());
        }
        assert_eq!(held, [0, 1], "{typed_for}: nor kept for the other address");
    };
    let choice = at("https://api.example.com/v1");
    for typed_for in [
        "https://api.openai.com/v1",
        "https://api.examp1e.com/v1",
        "https://api.example.com.evil.example/v1",
        "http://api.example.com/v1",
        "https://api.example.com:8443/v1",
        // The contract compares as `origin_of` reads them, and there a last dot is another name.
        "https://api.example.com./v1",
        "",
        " ",
        "api.example.com",
        "not an address",
        "https://me:pw@api.example.com/v1",
        "https://api.example.com/v1?key=1",
        "null",
    ] {
        refused(&choice, typed_for);
    }
    // http against https both ways, where http is allowed at all.
    refused(&at("https://192.168.1.5:11434/v1"), HOME);
    refused(&at(HOME), "https://192.168.1.5:11434/v1");
    // The page showed one service, the choice is another.
    refused(&openai(), "https://api.groq.com/openai/v1");

    // The same address, written another way.
    for (choice, typed_for) in [
        (&choice, "https://api.example.com"),
        (&choice, "https://api.example.com:443/v1"),
        (&choice, "HTTPS://API.Example.COM/v1/"),
        (&choice, " https://api.example.com/other "),
        (
            &at("https://API.example.com:443/v1"),
            "https://api.example.com",
        ),
        (
            &at("https://b\u{fc}cher.example/v1"),
            "https://xn--bcher-kva.example",
        ),
        (&openai(), "https://api.openai.com"),
        (&at(HOME), "http://192.168.1.5:11434"),
    ] {
        let (ai, keys) = new();
        ai.set_key(f, choice, "sk-new", typed_for).unwrap();
        assert_eq!(key_at(&keys, f, choice).as_deref(), Some("sk-new"));
    }
}

#[test]
fn clearing_leaves_none_of_the_features_keys() {
    let (ai, keys) = new();
    let f = AiFeature::Writing;
    let all = [
        openai(),
        remote(AiSource::Online, "groq", ""),
        remote(AiSource::LocalServer, "custom", HOME),
    ];
    for c in &all {
        set_key(&ai, f, c, "sk-any").unwrap();
    }
    set_key(&ai, AiFeature::Rulesheet, &openai(), "sk-other").unwrap();
    ai.clear_key(f).unwrap();
    for c in &all {
        assert_eq!(key_at(&keys, f, c), None);
    }
    assert!(key_at(&keys, AiFeature::Rulesheet, &openai()).is_some());
    save(&ai, f, &openai(), true).unwrap();
    assert_eq!(ai.info(f, &|_| true).state, AiState::NeedsKey);
    assert_eq!(code(ai.endpoint(f)), AiErrorCode::NoKey);
    assert!(matches!(ai.text_plan(f), TextPlan::Unusable(why) if code_in(&why) == Some("no_key")));
}

#[test]
fn a_key_is_copied_only_for_the_same_address() {
    let (ai, keys) = new();
    let (from, to) = (AiFeature::Writing, AiFeature::MeetingSummary);
    set_key(&ai, from, &openai(), "sk-one").unwrap();
    assert_eq!(
        code(ai.copy_key(from, to)),
        AiErrorCode::NoKey,
        "built in has no address"
    );
    save(&ai, to, &remote(AiSource::Online, "groq", ""), true).unwrap();
    assert_eq!(code(ai.copy_key(from, to)), AiErrorCode::NoKey);
    save(&ai, to, &openai(), true).unwrap();
    ai.copy_key(from, to).unwrap();
    assert_eq!(key_at(&keys, to, &openai()).as_deref(), Some("sk-one"));
}

/// K5: the environment's key is the agent's, at Anthropic, and only with no key of its own.
#[test]
fn the_environment_key_goes_only_to_the_agent_at_anthropic() {
    let ai = with_env_key();
    let agent = AiFeature::Agent;
    let info = ai.info(agent, &|_| true);
    assert!(info.key_from_env && !info.has_key && !info.not_tested);
    assert_eq!(info.state, AiState::Ready);
    let anthropic = agent.default_choice();
    assert!(ai.endpoint_of(agent, &anthropic).unwrap().has_key());
    assert_eq!(
        code(ai.endpoint_of(AiFeature::Writing, &anthropic)),
        AiErrorCode::NoKey
    );
    for url in [
        "https://api.anthropic.com:8443/v1",
        "https://api.anthropic.com.example.com/v1",
    ] {
        let elsewhere = remote(AiSource::Online, "custom", url);
        assert!(
            !ai.endpoint_of(agent, &elsewhere).unwrap().has_key(),
            "{url}"
        );
        save(&ai, agent, &elsewhere, true).unwrap();
        let info = ai.info(agent, &|_| true);
        assert!(info.not_tested && !info.key_from_env, "{url}");
    }
    set_key(&ai, agent, &anthropic, "sk-own").unwrap();
    save(&ai, agent, &anthropic, false).unwrap();
    let info = ai.info(agent, &|_| true);
    assert!(info.has_key && !info.key_from_env);
}

/// An `Ai` whose environment holds the agent's key, its choices loaded.
fn with_env_key() -> Ai {
    let ai = not_loaded_with_env_key();
    ai.load(AiSettings::default());
    ai
}

fn not_loaded_with_env_key() -> Ai {
    let env = FakeKeys {
        user: Mutex::new(Some("sk-ENV".into())),
        ..FakeKeys::default()
    };
    Ai::new(Arc::new(MemoryKeys::default()), Arc::new(env))
}

/// A trial build (`--features trial`): a key held on this PC is never the agent's.
#[cfg(feature = "trial")]
#[test]
fn a_trial_build_never_gives_the_agent_this_pcs_key() {
    assert_eq!(code(with_env_key().agent_start()), AiErrorCode::NoKey);
}

/// The app's own `ai()`, with a planted key in this process's environment.
#[cfg(feature = "trial")]
#[test]
#[serial_test::serial]
fn a_trial_builds_own_configuration_reads_no_key() {
    let name = crate::agent::KEY_VAR;
    let saved = std::env::var_os(name);
    std::env::set_var(name, "sk-ant-planted-never-used");
    ai().load(AiSettings::default());
    let start = ai().agent_start();
    match saved {
        Some(value) => std::env::set_var(name, value),
        None => std::env::remove_var(name),
    }
    assert_eq!(code(start), AiErrorCode::NoKey);
}

#[test]
fn the_agent_starts_as_today_by_default() {
    let (choice, key) = with_env_key().agent_start().unwrap();
    assert_eq!(choice, AiFeature::Agent.default_choice());
    let key = key.expect("the environment's key");
    assert_eq!(key.expose(), "sk-ENV");
    assert!(!format!("{key:?}{key}").contains("ENV"));
    // Its own key comes first; with none at all it doesn't start.
    let ai = with_env_key();
    set_key(&ai, AiFeature::Agent, &choice, "sk-own").unwrap();
    let own = ai.agent_start().unwrap().1;
    assert_eq!(own.expect("its own key").expose(), "sk-own");
    assert_eq!(code(new().0.agent_start()), AiErrorCode::NoKey);
}

/// Until the settings file is read the agent never starts, whatever it says there, and never with
/// the environment's key.
#[test]
fn the_agent_does_not_start_before_the_saved_choices_are_loaded() {
    let agent = AiFeature::Agent;
    let local = remote(AiSource::LocalServer, "ollama", "");
    for (saved, then) in [
        (agent.safe_choice(), Some(AiErrorCode::Unsupported)),
        (local, None),
        (agent.default_choice(), None),
    ] {
        let ai = not_loaded_with_env_key();
        assert_eq!(code(ai.agent_start()), AiErrorCode::NotReady);
        assert_eq!(ai.choice(agent).source, AiSource::Off);
        let info = ai.info(agent, &|_| true);
        assert!(!info.key_from_env && info.state == AiState::Off);
        let mut settings = AiSettings::default();
        settings.set(agent, saved.clone());
        ai.load(settings);
        match ai.agent_start() {
            Ok((choice, key)) => {
                assert_eq!((then, choice), (None, saved.clone()));
                assert_eq!(key.is_some(), is_anthropic(&saved));
            }
            Err(e) => assert_eq!(Some(e.code), then),
        }
    }
}

/// The same for text and speech: only the built-in models answer, and no key is looked up.
#[test]
fn before_the_saved_choices_are_loaded_only_built_in_models_answer() {
    let ai = not_loaded_with_env_key();
    // The yeses come first, and a key is there for the asking.
    ai.load_consents(|_| Ok(Some(r#"["https://api.openai.com:443"]"#.into())));
    for f in AiFeature::ALL {
        if !f.is_speech() {
            set_key(&ai, f, &openai(), "sk-saved").unwrap();
            assert_eq!(code(ai.models(f, &openai())), AiErrorCode::NotReady);
            assert_eq!(code(ai.test(f, &openai(), None)), AiErrorCode::NotReady);
        }
        assert_eq!(ai.choice(f), f.safe_choice());
        assert!(ai.endpoint(f).unwrap().is_none() && ai.ran_on(f).is_none());
        assert!(ai.text_plan(f) == TextPlan::BuiltIn);
    }
    let anthropic = AiFeature::Agent.default_choice();
    let e = code(ai.test(AiFeature::Agent, &anthropic, None));
    assert_eq!(e, AiErrorCode::NotReady, "nor the environment's key");
}

/// Saving one choice before the others are read would put today's defaults over them.
#[test]
fn a_choice_is_not_saved_before_the_others_are_loaded() {
    let ai = not_loaded_with_env_key();
    let r = ai.choose(
        AiFeature::Writing,
        &openai(),
        true,
        |_, _| panic!("no yes is stored"),
        |_| panic!("nothing is saved"),
    );
    assert_eq!(code(r), AiErrorCode::NotReady);
}

#[test]
fn an_agent_that_is_off_does_not_start() {
    let ai = with_env_key();
    let mut saved = AiSettings::default();
    saved.set(AiFeature::Agent, AiFeature::Agent.safe_choice());
    ai.load(saved);
    assert_eq!(code(ai.agent_start()), AiErrorCode::Unsupported);
}

#[test]
fn an_agent_on_a_local_server_starts_without_a_key() {
    let ai = with_env_key();
    let local = remote(AiSource::LocalServer, "ollama", "");
    save(&ai, AiFeature::Agent, &local, false).unwrap();
    let (choice, key) = ai.agent_start().unwrap();
    assert_eq!(choice.source, AiSource::LocalServer);
    assert!(key.is_none(), "never the environment's key");
}

/// K5: the environment's key goes to no other host, not even one that speaks Anthropic's API.
#[test]
fn an_agent_at_another_host_never_gets_the_environment_key() {
    let ai = with_env_key();
    let agent = AiFeature::Agent;
    for url in [
        "https://ai.example.com/v1",
        "https://api.anthropic.com.example.com/v1",
        "https://api.anthropic.com:8443/v1",
        HOME,
    ] {
        let mut other = remote(AiSource::Online, "custom", url);
        other.api = AiApi::Anthropic;
        save(&ai, agent, &other, true).unwrap();
        assert!(ai.agent_start().unwrap().1.is_none(), "{url}");
    }
    // A service that needs a key says so instead.
    save(&ai, agent, &openai(), true).unwrap();
    assert_eq!(code(ai.agent_start()), AiErrorCode::NoKey);
    set_key(&ai, agent, &openai(), "sk-open").unwrap();
    let key = ai.agent_start().unwrap().1;
    assert_eq!(key.expect("the saved key").expose(), "sk-open");
}

#[test]
fn an_agent_whose_address_has_no_yes_does_not_start() {
    let ai = with_env_key();
    let agent = AiFeature::Agent;
    for url in ["https://ai.example.com/v1", HOME] {
        let other = remote(AiSource::Online, "custom", url);
        set_key(&ai, agent, &other, "sk-other").unwrap();
        let mut saved = AiSettings::default();
        saved.set(agent, other);
        ai.load(saved);
        assert_eq!(code(ai.agent_start()), AiErrorCode::NotConfirmed, "{url}");
    }
}

#[test]
fn a_key_never_reaches_the_page_the_settings_or_an_error() {
    let (ai, _) = new();
    let f = AiFeature::Writing;
    set_key(&ai, f, &openai(), "sk-SECRET").unwrap();
    save(&ai, f, &openai(), true).unwrap();
    let page = serde_json::to_string(&ai.config(&|_| true)).unwrap();
    let settings = serde_json::to_string(&ai.lock().saved).unwrap();
    let plan = ai.text_plan(f);
    let TextPlan::Remote { key, .. } = &plan else {
        panic!("a remote plan");
    };
    let typed = set_key(&ai, f, &openai(), "sk-SECRET\nmore").unwrap_err();
    let shown = format!("{page}{settings}{key:?}{typed:?}");
    assert!(!shown.contains("SECRET"), "{shown}");
}

struct Broken;

impl KeyStore for Broken {
    fn get(&self, _: AiFeature, _: &str) -> Result<Option<ApiKey>, StoreFailed> {
        Err(StoreFailed)
    }
    fn set(&self, _: AiFeature, _: &str, _: &ApiKey) -> Result<(), StoreFailed> {
        Err(StoreFailed)
    }
    fn remove(&self, _: AiFeature, _: &str) -> Result<(), StoreFailed> {
        Err(StoreFailed)
    }
    fn clear(&self, _: AiFeature) -> Result<(), StoreFailed> {
        Err(StoreFailed)
    }
}

/// Memory keys that refuse to write `sk-writing` for one feature.
struct Refuses(Arc<MemoryKeys>, Option<AiFeature>);

impl KeyStore for Refuses {
    fn get(&self, f: AiFeature, origin: &str) -> Result<Option<ApiKey>, StoreFailed> {
        self.0.get(f, origin)
    }
    fn set(&self, f: AiFeature, origin: &str, key: &ApiKey) -> Result<(), StoreFailed> {
        if self.1 == Some(f) && key.expose() == "sk-writing" {
            return Err(StoreFailed);
        }
        self.0.set(f, origin, key)
    }
    fn remove(&self, f: AiFeature, origin: &str) -> Result<(), StoreFailed> {
        self.0.remove(f, origin)
    }
    fn clear(&self, f: AiFeature) -> Result<(), StoreFailed> {
        self.0.clear(f)
    }
}

#[test]
fn a_key_store_that_fails_is_told_and_nothing_is_sent() {
    let ai = Ai::new(Arc::new(Broken), Arc::new(FakeKeys::default()));
    ai.load(AiSettings::default());
    let f = AiFeature::Writing;
    assert_eq!(
        code(set_key(&ai, f, &openai(), "sk-x")),
        AiErrorCode::KeyStore
    );
    assert_eq!(code(ai.clear_key(f)), AiErrorCode::KeyStore);
    assert_eq!(code(ai.models(f, &openai())), AiErrorCode::KeyStore);
}

#[test]
fn a_choice_keeps_only_what_its_feature_can_use() {
    let price = |n| {
        Some(AiPrice {
            input_per_mtok: n,
            output_per_mtok: 1.0,
        })
    };
    let agent = |n| AiChoice {
        price: price(n),
        ..openai()
    };
    let kept = |c: AiChoice, f: AiFeature| c.checked(f).unwrap().price;
    assert!(kept(agent(1.0), AiFeature::Agent).is_some());
    assert!(kept(agent(1.0), AiFeature::Writing).is_none());
    for bad in [0.0, -1.0, f64::NAN, f64::INFINITY] {
        assert!(kept(agent(bad), AiFeature::Agent).is_none(), "{bad}");
    }
    let file = AiChoice {
        gguf_path: Some("C:/m/x.gguf".into()),
        ..AiFeature::Writing.default_choice()
    };
    assert!(file
        .checked(AiFeature::Writing)
        .unwrap()
        .gguf_path
        .is_some());
    assert!(file
        .checked(AiFeature::FinalSpeech)
        .unwrap()
        .gguf_path
        .is_none());
    for (c, f) in [
        (
            remote(AiSource::Online, "anthropic", ""),
            AiFeature::FinalSpeech,
        ),
        (openai(), AiFeature::LiveSpeech),
        (AiFeature::Writing.default_choice(), AiFeature::Agent),
        (remote(AiSource::Online, "nobody", ""), AiFeature::Writing),
    ] {
        assert_eq!(code(c.checked(f)), AiErrorCode::Unsupported, "{c:?} {f:?}");
    }
    // A service's own address is shown by its name; any other by its host.
    let elsewhere = remote(AiSource::Online, "openai", "https://proxy.example.com/v1");
    assert_eq!(elsewhere.service_name(), "proxy.example.com");
    assert_eq!(openai().service_name(), "OpenAI");
}

#[test]
fn a_model_file_that_is_not_one_is_refused_before_it_is_saved() {
    let (ai, _) = new();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("notes.gguf");
    std::fs::write(&path, "not a model").unwrap();
    let c = AiChoice {
        gguf_path: Some(path.to_string_lossy().into_owned()),
        ..AiFeature::Writing.default_choice()
    };
    let e = save(&ai, AiFeature::Writing, &c, false).unwrap_err();
    assert_eq!(e.code, AiErrorCode::Unsupported);
    assert!(e.detail.unwrap().contains("isn't a GGUF"));
}

/// Refused before anything looks at it: saving, testing and listing, and in a settings file.
#[cfg(windows)]
#[test]
fn a_model_file_on_the_network_is_refused() {
    let (ai, _) = new();
    let f = AiFeature::MeetingSummary;
    for path in [
        r"\\server\share\m.gguf",
        "//server/share/m.gguf",
        r" \\Server\share\m.gguf",
        r"\\?\UNC\server\share\m.gguf",
        "//?/unc/server/share/m.gguf",
        r"\\.\C:\m.gguf",
        r"\\?\C:\m.gguf",
    ] {
        let c = AiChoice {
            gguf_path: Some(path.into()),
            ..f.default_choice()
        };
        for e in [
            save(&ai, f, &c, true).unwrap_err(),
            ai.test(f, &c, None).unwrap_err(),
            ai.models(f, &c).unwrap_err(),
        ] {
            assert_eq!(e.code, AiErrorCode::Unsupported, "{path}");
            assert_eq!(e.detail.as_deref(), Some(whisper_ai::llm::NOT_ON_THIS_PC));
        }
        let mut saved = AiSettings::default();
        saved.set(f, c);
        let stored = serde_json::to_value(&saved).unwrap();
        let read: AiSettings = serde_json::from_value(stored).unwrap();
        assert_eq!(read.get(f), &f.safe_choice(), "{path}");
    }
}

#[test]
fn the_test_sound_is_whispers_own_and_long_enough() {
    let seconds = test_sound().len() as f32 / 16_000.0;
    assert!((1.0..10.0).contains(&seconds), "{seconds}");
}

/// Speech runs on this PC only: no source but the built-in model (live words may be off), and a
/// saved address is dropped at load, so no audio is sent anywhere.
#[test]
fn speech_never_leaves_this_pc() {
    use AiSource::{Builtin, Off};
    assert_eq!(AiFeature::LiveSpeech.sources(), vec![Builtin, Off]);
    assert_eq!(AiFeature::FinalSpeech.sources(), vec![Builtin]);
    assert_eq!(AiFeature::MeetingSpeech.sources(), vec![Builtin]);
    let own = remote(AiSource::LocalServer, "custom", "http://localhost:9000/v1");
    let speech = [
        AiFeature::LiveSpeech,
        AiFeature::FinalSpeech,
        AiFeature::MeetingSpeech,
    ];
    let (ai, _) = new();
    for f in speech {
        for c in [openai(), own.clone()] {
            let no = AiErrorCode::Unsupported;
            assert_eq!(code(save(&ai, f, &c, true)), no, "{f:?}");
            assert_eq!(code(set_key(&ai, f, &c, "sk-x")), no, "{f:?}");
            assert_eq!(code(ai.models(f, &c)), no, "{f:?}");
            assert_eq!(code(ai.test(f, &c, None)), no, "{f:?}");
        }
    }
    // Either kind of address, on its own, is noticed.
    for c in [openai(), own.clone()] {
        let mut one = AiSettings::default();
        one.set(AiFeature::MeetingSpeech, c);
        assert!(speech_was_elsewhere(&serde_json::to_value(&one).unwrap()));
    }
    // A settings file from when speech could run at an address.
    let mut saved = AiSettings::default();
    saved.set(AiFeature::FinalSpeech, openai());
    saved.set(AiFeature::MeetingSpeech, own);
    saved.set(AiFeature::Writing, openai());
    let stored = serde_json::to_value(&saved).unwrap();
    assert!(speech_was_elsewhere(&stored));
    let read: AiSettings = serde_json::from_value(stored).unwrap();
    for f in speech {
        assert_eq!(read.get(f), &f.safe_choice(), "{f:?}");
    }
    assert_eq!(read.writing.source, AiSource::Online, "writing stays");
    let again = serde_json::to_value(&read).unwrap();
    assert!(!speech_was_elsewhere(&again), "told once");
}

#[test]
fn one_call_saves_writing_the_rulesheet_and_summaries_together() {
    use AiFeature::{MeetingSummary, Rulesheet, Writing};
    let three = [Writing, Rulesheet, MeetingSummary];
    let (ai, keys) = new();
    let c = openai();
    set_key(&ai, Writing, &c, "sk-writing").unwrap();

    // No yes: nothing is saved, and the key goes nowhere.
    let r = ai.choose_writing(
        &c,
        false,
        None,
        |_, _| panic!("no yes to keep"),
        |_| panic!("nothing to save"),
    );
    assert_eq!(code(r), AiErrorCode::NotConfirmed);
    assert_eq!(key_at(&keys, Rulesheet, &c), None);

    // A save that fails changes none of them.
    let fails = |_| Err("disk full".to_string());
    assert!(ai
        .choose_writing(&c, true, None, |_, _| Ok(()), fails)
        .is_err());
    assert!(three.iter().all(|&f| !ai.choice(f).is_remote()));

    // One yes covers all three, saved once, with Writing's key.
    let (ai, keys) = new();
    set_key(&ai, Writing, &c, "sk-writing").unwrap();
    let mut kept = Vec::new();
    let mut saves = Vec::new();
    let keep = |key: &str, _: &str| {
        kept.push(key.to_string());
        Ok(())
    };
    ai.choose_writing(&c, true, None, keep, |s| {
        saves.push(s);
        Ok(())
    })
    .unwrap();
    assert_eq!(saves.len(), 1);
    for f in three {
        assert_eq!(saves[0].get(f).source, AiSource::Online, "{f:?}");
        assert_eq!(ai.choice(f).source, AiSource::Online, "{f:?}");
        assert_eq!(key_at(&keys, f, &c).as_deref(), Some("sk-writing"), "{f:?}");
        assert!(kept.contains(&format!("ai.consent.{}", f.id())), "{f:?}");
    }
    // The agent keeps its own choice.
    let agent = AiFeature::Agent;
    assert_eq!(saves[0].get(agent), AiSettings::default().get(agent));
    assert_eq!(key_at(&keys, AiFeature::Agent, &c), None);

    // A key store that fails saves nothing.
    let broken = Ai::new(Arc::new(Broken), Arc::new(FakeKeys::default()));
    broken.load(AiSettings::default());
    let r = broken.choose_writing(&c, true, None, |_, _| Ok(()), |_| panic!("nothing to save"));
    assert_eq!(code(r), AiErrorCode::KeyStore);

    // Built in needs no yes.
    let (ai, _) = new();
    let builtin = AiFeature::Writing.default_choice();
    ai.choose_writing(&builtin, false, None, |_, _| panic!("no yes"), |_| Ok(()))
        .unwrap();
}

#[test]
fn a_step_that_fails_partway_leaves_no_new_key_and_loses_no_old_one() {
    use AiFeature::{MeetingSummary, Rulesheet, Writing};
    let c = openai();
    // What fails: the second yes, the second key copy, or the settings write.
    for step in ["yes", "copy", "save"] {
        for (older, without) in [(Rulesheet, MeetingSummary), (MeetingSummary, Rulesheet)] {
            let keys = Arc::new(MemoryKeys::default());
            let refuses = (step == "copy").then_some(MeetingSummary);
            let store = Arc::new(Refuses(keys.clone(), refuses));
            let ai = Ai::new(store, Arc::new(FakeKeys::default()));
            ai.load(AiSettings::default());
            set_key(&ai, Writing, &c, "sk-writing").unwrap();
            set_key(&ai, older, &c, "sk-older").unwrap();
            let mut asked = 0;
            let keep = |_: &str, _: &str| {
                asked += 1;
                anyhow::ensure!(step != "yes" || asked < 2, "disk full");
                Ok(())
            };
            let save = |_| {
                assert_eq!(step, "save", "nothing to save");
                Err("disk full".to_string())
            };
            assert!(
                ai.choose_writing(&c, true, None, keep, save).is_err(),
                "{step}"
            );
            let at = |f| key_at(&keys, f, &c);
            assert_eq!(at(older).as_deref(), Some("sk-older"), "{step} {older:?}");
            assert_eq!(at(without), None, "{step} {without:?}");
            assert_eq!(at(Writing).as_deref(), Some("sk-writing"), "{step}");
            let three = [Writing, Rulesheet, MeetingSummary];
            assert!(three.iter().all(|&f| !ai.choice(f).is_remote()), "{step}");
        }
    }
}

#[test]
fn another_features_key_goes_to_all_three_in_the_same_save() {
    use AiFeature::{MeetingSummary, Rulesheet, Writing};
    let c = openai();
    let three = [Writing, Rulesheet, MeetingSummary];
    let (ai, keys) = new();
    // Writing holds an older key for that address: the one chosen is the rulesheet's.
    set_key(&ai, Writing, &c, "sk-older").unwrap();
    set_key(&ai, Rulesheet, &c, "sk-chosen").unwrap();
    let from = Some(Rulesheet);
    let at = |f| key_at(&keys, f, &c);

    let fails = |_| Err("disk full".to_string());
    assert!(ai
        .choose_writing(&c, true, from, |_, _| Ok(()), fails)
        .is_err());
    assert_eq!(at(Writing).as_deref(), Some("sk-older"));
    assert_eq!(at(Rulesheet).as_deref(), Some("sk-chosen"));
    assert_eq!(at(MeetingSummary), None);

    ai.choose_writing(&c, true, from, |_, _| Ok(()), |_| Ok(()))
        .unwrap();
    for f in three {
        assert_eq!(at(f).as_deref(), Some("sk-chosen"), "{f:?}");
    }

    // No key there: nothing is saved.
    let (ai, _) = new();
    let r = ai.choose_writing(&c, true, from, |_, _| Ok(()), |_| panic!("nothing to save"));
    assert_eq!(code(r), AiErrorCode::NoKey);
}
