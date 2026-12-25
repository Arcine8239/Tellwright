//! Where each AI feature runs: the built-in models, the user's own server, or an online service with
//! the user's own key and model (the AI choice contract, v1.4).
//!
//! `Ai` holds the saved choices, the addresses the user said yes to, and the key store. Everything
//! that sends the user's words asks it, at the moment of sending:
//! - a choice that left this PC without the user's yes runs as built in, never online;
//! - a key goes only to the address it was saved for;
//! - what can't be used says why, and nothing takes its place.
//!
//! Reads come from memory, so no paste or take waits for the settings file or whisper.db.

mod keys;
mod types;

pub use keys::{KeyStore, StoreFailed};
pub use types::*;

use crate::agent::key::KeySource;
use crate::store::db::Db;
use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter};
use whisper_ai::llm::{Llm, Outcome, Priority, Prompt, Queue, Recorded, Role, Roles};
use whisper_ai::providers::{
    code_in, context_of, list_models, ApiKey, Endpoint, Error, Kind, Place, TextModel,
};
use whisper_ai::speech::remote::Remote;

/// Told to every window when a choice, a key or a feature's state changed.
pub const CHANGED: &str = "ai-config-changed";
/// The one address the agent's environment key may go to, and that needs no yes: today's agent.
const ANTHROPIC: &str = "https://api.anthropic.com/v1";
/// The agent's model when the user named none, for the test button.
const AGENT_MODEL: &str = "claude-haiku-5-5";
/// How much a model reads when neither the user nor its server says.
const UNKNOWN_CONTEXT: u32 = 8192;
/// How much of a big model's context a summary or a rulesheet uses: longer meetings are read in
/// parts, so nothing is lost, and one request stays quick and cheap.
const MOST_SUMMARY_CONTEXT: u32 = 32_768;
const MOST_RULESHEET_CONTEXT: u32 = 8192;
/// How long to wait before a settings file that couldn't be read is read again.
const LOAD_AGAIN: Duration = Duration::from_secs(5);
const TEST_TIME: Duration = Duration::from_secs(120);
/// The one sound a speech test sends: a computer voice, never the user's.
const TEST_SOUND: &[u8] = include_bytes!("../../../ai/tests/fixtures/speech/plain.wav");

/// The user's yes for an address, as whisper.db keeps it.
fn consent_key(feature: AiFeature) -> String {
    format!("ai.consent.{}", feature.id())
}

#[derive(Default)]
struct State {
    /// The settings file's choices; `None` until they are loaded. Until then every feature is built
    /// in, the agent is off, and no key is looked up: today's default is never a guess at them.
    saved: Option<AiSettings>,
    /// The addresses (origins) the user said yes to, per feature.
    yes: BTreeSet<(AiFeature, String)>,
    /// What an online service said its model reads, by address and model.
    contexts: HashMap<(String, String), u32>,
    /// Features whose server didn't answer the last list or test.
    down: BTreeSet<AiFeature>,
}

/// Where a text feature's jobs go, as `meeting::models` sets it up.
#[derive(Clone, PartialEq)]
pub enum TextPlan {
    BuiltIn,
    Remote {
        choice: AiChoice,
        key: Option<ApiKey>,
    },
    /// Its jobs fail with this.
    Unusable(String),
}

pub struct Ai {
    keys: Arc<dyn KeyStore>,
    env: Arc<dyn KeySource>,
    st: Mutex<State>,
    /// One choice is saved at a time. Reads never wait for it.
    saving: Mutex<()>,
}

/// The app's one configuration.
pub fn ai() -> &'static Ai {
    static AI: OnceLock<Ai> = OnceLock::new();
    AI.get_or_init(|| Ai::new(keys::app_store(), crate::agent::key::system()))
}

/// `feature`'s choice as it runs now.
pub fn choice(feature: AiFeature) -> AiChoice {
    ai().choice(feature)
}

/// `feature`'s address with its key, and its model; `None` when it is built in or off.
pub fn endpoint(feature: AiFeature) -> Result<Option<(Endpoint, String)>, AiError> {
    ai().endpoint(feature)
}

/// The agent's choice and the key for its address, for the agent's own process; an error when it
/// must not start.
pub fn agent_start() -> Result<(AiChoice, Option<ApiKey>), AiError> {
    ai().agent_start()
}

/// The name of the service or computer `feature` runs on; `None` is this PC.
pub fn ran_on(feature: AiFeature) -> Option<String> {
    ai().ran_on(feature)
}

fn not_loaded() -> AiError {
    AiError::new(
        AiErrorCode::NotReady,
        "Tellwright is still loading your AI choices. Try again in a moment.",
    )
}

fn store_failed(_: StoreFailed) -> AiError {
    AiError::new(
        AiErrorCode::KeyStore,
        "Windows Credential Manager didn't answer",
    )
}

/// A failure's text as a queue job carries it: the words, then the contract's code.
fn job_text(e: &AiError) -> String {
    let code = serde_json::to_value(e.code).unwrap_or_default();
    let detail = e.detail.as_deref().unwrap_or("it can't be used");
    format!("{detail} [ai:{}]", code.as_str().unwrap_or("bad_reply"))
}

impl Ai {
    pub fn new(keys: Arc<dyn KeyStore>, env: Arc<dyn KeySource>) -> Ai {
        Ai {
            keys,
            env,
            st: Mutex::new(State::default()),
            saving: Mutex::new(()),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.st.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn saved(&self, feature: AiFeature) -> Option<AiChoice> {
        let st = self.lock();
        st.saved.as_ref().map(|s| s.get(feature).clone())
    }

    /// The choices the settings file holds.
    pub fn load(&self, saved: AiSettings) {
        self.lock().saved = Some(saved);
    }

    /// The addresses the user said yes to, once whisper.db is open. A list that can't be read is no
    /// yes: those features run as built in.
    pub fn load_consents(&self, read: impl Fn(&str) -> anyhow::Result<Option<String>>) {
        let mut yes = BTreeSet::new();
        for feature in AiFeature::ALL {
            match read(&consent_key(feature)) {
                Ok(Some(list)) => {
                    let origins: Vec<String> = serde_json::from_str(&list).unwrap_or_default();
                    yes.extend(origins.into_iter().map(|o| (feature, o)));
                }
                Ok(None) => {}
                Err(e) => log::warn!("ai: the yes for {} can't be read: {e:#}", feature.id()),
            }
        }
        self.lock().yes = yes;
    }

    /// Whether `choice` needs the user's yes: anything that leaves this PC, but for the agent at
    /// Anthropic, which is what the app does already.
    fn needs_yes(feature: AiFeature, choice: &AiChoice) -> bool {
        let at_home = choice.place() == Some(Place::ThisPc);
        let todays = feature == AiFeature::Agent && is_anthropic(choice);
        choice.is_remote() && !at_home && !todays
    }

    fn has_yes(&self, feature: AiFeature, choice: &AiChoice) -> bool {
        let Some(origin) = choice.origin() else {
            return false;
        };
        self.lock().yes.contains(&(feature, origin))
    }

    pub fn choice(&self, feature: AiFeature) -> AiChoice {
        let Some(saved) = self.saved(feature) else {
            return feature.safe_choice();
        };
        if !saved.is_remote() {
            return saved;
        }
        let said_yes = self.has_yes(feature, &saved);
        if Self::needs_yes(feature, &saved) && !said_yes {
            return feature.safe_choice();
        }
        let http = saved.address().starts_with("http:");
        AiChoice {
            allow_http: said_yes && http && saved.place() == Some(Place::HomeNetwork),
            ..saved
        }
    }

    /// The key `feature` sends to `choice`'s address: the one saved for that address, else, for the
    /// agent at Anthropic only, the one in the environment (K5).
    fn key(&self, feature: AiFeature, choice: &AiChoice) -> Result<Option<ApiKey>, AiError> {
        if self.lock().saved.is_none() {
            return Err(not_loaded());
        }
        let Some(origin) = choice.origin() else {
            return Ok(None);
        };
        let stored = self.keys.get(feature, &origin).map_err(store_failed)?;
        Ok(stored.or_else(|| self.env_key(feature, choice)))
    }

    fn env_key(&self, feature: AiFeature, choice: &AiChoice) -> Option<ApiKey> {
        if feature != AiFeature::Agent || !is_anthropic(choice) {
            return None;
        }
        ApiKey::new(&crate::agent::key::read(&*self.env, crate::agent::KEY_VAR)?)
    }

    /// `choice`'s address with its key. K1b: nothing is attached for a home-network http address the
    /// user hasn't said yes to; it is refused.
    fn endpoint_of(&self, feature: AiFeature, choice: &AiChoice) -> Result<Endpoint, AiError> {
        if !choice.is_remote() {
            return Err(AiError::new(
                AiErrorCode::Unsupported,
                "this choice has no address",
            ));
        }
        let api = match choice.api {
            AiApi::Openai => whisper_ai::providers::Api::Openai,
            AiApi::Anthropic => whisper_ai::providers::Api::Anthropic,
        };
        let (address, name) = (choice.address(), choice.service_name());
        let said_yes = self.has_yes(feature, choice);
        // The address first: a refused one never has the key looked up.
        Endpoint::new(&address, said_yes, api, None, &name)?;
        let key = self.key(feature, choice)?;
        if key.is_none() && choice.needs_key() {
            return Err(AiError::new(
                AiErrorCode::NoKey,
                format!("{name} needs your API key"),
            ));
        }
        Ok(Endpoint::new(&address, said_yes, api, key, &name)?)
    }

    pub fn endpoint(&self, feature: AiFeature) -> Result<Option<(Endpoint, String)>, AiError> {
        let choice = self.choice(feature);
        if !choice.is_remote() {
            return Ok(None);
        }
        let endpoint = self.endpoint_of(feature, &choice)?;
        named(feature, &choice)?;
        Ok(Some((endpoint, choice.model)))
    }

    /// See the free `agent_start`. The key is the one saved for the choice's own address; the
    /// environment's counts only at Anthropic's (K5, `env_key`).
    pub fn agent_start(&self) -> Result<(AiChoice, Option<ApiKey>), AiError> {
        let agent = AiFeature::Agent;
        // First of all: the default needs no yes, but it isn't the user's choice until it is read.
        let saved = self.saved(agent).ok_or_else(not_loaded)?;
        if !saved.is_remote() {
            return Err(AiError::new(AiErrorCode::Unsupported, "the agent is off"));
        }
        // `choice` would give "off" for this one; the caller is told why instead.
        if Self::needs_yes(agent, &saved) && !self.has_yes(agent, &saved) {
            return Err(AiError::new(
                AiErrorCode::NotConfirmed,
                saved.service_name(),
            ));
        }
        let choice = self.choice(agent);
        // The address rules and a service's missing key.
        self.endpoint_of(agent, &choice)?;
        named(agent, &choice)?;
        let key = self.key(agent, &choice)?;
        if key.is_none() && (choice.needs_key() || is_anthropic(&choice)) {
            let name = choice.service_name();
            return Err(AiError::new(
                AiErrorCode::NoKey,
                format!("{name} needs your API key"),
            ));
        }
        Ok((choice, key))
    }

    pub fn ran_on(&self, feature: AiFeature) -> Option<String> {
        let choice = self.choice(feature);
        let away = choice.is_remote() && choice.place() != Some(Place::ThisPc);
        away.then(|| choice.service_name())
    }

    fn info(&self, feature: AiFeature, built_in: &dyn Fn(AiFeature) -> bool) -> AiFeatureInfo {
        let choice = self.choice(feature);
        let stored = choice.origin().map(|o| self.keys.get(feature, &o));
        let has_key = matches!(stored, Some(Ok(Some(_))));
        let key_from_env = !has_key && self.env_key(feature, &choice).is_some();
        let file = choice.gguf_path.as_deref();
        let state = match choice.source {
            AiSource::Off => AiState::Off,
            AiSource::Builtin if file.is_some_and(|f| !file_is_here(f)) => AiState::NeedsModel,
            AiSource::Builtin if file.is_none() && !built_in(feature) => AiState::NotAvailable,
            AiSource::Builtin => AiState::Ready,
            _ if choice.needs_key() && !has_key && !key_from_env => AiState::NeedsKey,
            _ if named(feature, &choice).is_err() => AiState::NeedsModel,
            _ if self.lock().down.contains(&feature) => AiState::Unreachable,
            _ => AiState::Ready,
        };
        let runs_on = match (choice.is_remote(), file) {
            (true, _) => AiRunsOn {
                local: choice.place() == Some(Place::ThisPc),
                name: choice.service_name(),
            },
            (false, Some(file)) => AiRunsOn {
                local: true,
                name: file_name(file),
            },
            (false, None) => AiRunsOn {
                local: true,
                name: "Built-in model".into(),
            },
        };
        AiFeatureInfo {
            feature,
            sources: feature.sources(),
            state,
            has_key,
            key_from_env,
            not_tested: feature == AiFeature::Agent && choice.is_remote() && !is_anthropic(&choice),
            runs_on,
            choice,
        }
    }

    pub fn config(&self, built_in: &dyn Fn(AiFeature) -> bool) -> AiConfig {
        AiConfig {
            features: AiFeature::ALL.map(|f| self.info(f, built_in)).to_vec(),
            providers: presets(),
        }
    }

    /// First run: Writing, the rulesheet and meeting summaries run at one place. All three are
    /// saved or none, one yes covers them, and Writing's saved key for that address goes with them.
    /// With `key_from`, that feature's key for the address goes to all three instead.
    pub fn choose_writing(
        &self,
        choice: &AiChoice,
        confirmed: bool,
        key_from: Option<AiFeature>,
        keep_yes: impl FnMut(&str, &str) -> anyhow::Result<()>,
        save: impl FnOnce(AiSettings) -> Result<(), String>,
    ) -> Result<(), AiError> {
        use AiFeature::{MeetingSummary, Rulesheet, Writing};
        let three = [Writing, Rulesheet, MeetingSummary];
        self.choose_for(&three, key_from, choice, confirmed, keep_yes, save)
    }

    /// Saves `choice` for `feature`. Nothing is sent. The first time it leaves this PC for an
    /// address it needs the user's yes, which `keep_yes` stores before the choice is saved.
    pub fn choose(
        &self,
        feature: AiFeature,
        choice: &AiChoice,
        confirmed: bool,
        keep_yes: impl FnMut(&str, &str) -> anyhow::Result<()>,
        save: impl FnOnce(AiSettings) -> Result<(), String>,
    ) -> Result<(), AiError> {
        self.choose_for(&[feature], None, choice, confirmed, keep_yes, save)
    }

    /// `choose` for every one of `features`. The others get the key of `key_from`, or of the
    /// first of them.
    fn choose_for(
        &self,
        features: &[AiFeature],
        key_from: Option<AiFeature>,
        choice: &AiChoice,
        confirmed: bool,
        mut keep_yes: impl FnMut(&str, &str) -> anyhow::Result<()>,
        save: impl FnOnce(AiSettings) -> Result<(), String>,
    ) -> Result<(), AiError> {
        // Every choice is checked, and every yes asked for, before anything is kept.
        let choices = features
            .iter()
            .map(|&f| Ok((f, choice.checked(f)?)))
            .collect::<Result<Vec<_>, AiError>>()?;
        let _one = self.saving.lock().unwrap_or_else(|e| e.into_inner());
        // One choice is saved with all the others: never with ones that weren't read.
        let mut settings = self.lock().saved.clone().ok_or_else(not_loaded)?;
        for (_, choice) in &choices {
            if let Some(file) = &choice.gguf_path {
                whisper_ai::llm::read_gguf(std::path::Path::new(file))
                    .map_err(|e| AiError::new(AiErrorCode::Unsupported, format!("{e:#}")))?;
            }
        }
        let unasked: Vec<_> = choices
            .iter()
            .filter(|(f, c)| Self::needs_yes(*f, c) && !self.has_yes(*f, c))
            .collect();
        if let Some((_, choice)) = unasked.first().filter(|_| !confirmed) {
            return Err(AiError::new(
                AiErrorCode::NotConfirmed,
                choice.service_name(),
            ));
        }
        for &(feature, ref choice) in unasked {
            let origin = choice.origin().unwrap_or_default();
            let mut origins: Vec<String> = {
                let st = self.lock();
                let own = st.yes.iter().filter(|(f, _)| *f == feature);
                own.map(|(_, o)| o.clone()).collect()
            };
            origins.push(origin.clone());
            let list = serde_json::to_string(&origins).unwrap_or_default();
            keep_yes(&consent_key(feature), &list).map_err(|e| {
                log::warn!("ai: the yes for {} wasn't saved: {e:#}", feature.id());
                AiError::new(AiErrorCode::NotConfirmed, "your yes couldn't be saved")
            })?;
            self.lock().yes.insert((feature, origin));
        }
        let origin = choices[0].1.origin().unwrap_or_default();
        for (feature, mut choice) in choices {
            let home = choice.place() == Some(Place::HomeNetwork);
            choice.allow_http = home && choice.address().starts_with("http:");
            settings.set(feature, choice);
        }
        // The settings write can't undo a key write, so the copies are put back by hand.
        let mut before = Vec::new();
        let done = self
            .copy_to_the_others(features, key_from, &origin, &mut before)
            .and_then(|()| {
                save(settings.clone()).map_err(|e| {
                    AiError::new(
                        AiErrorCode::Unsupported,
                        format!("the choice wasn't saved: {e}"),
                    )
                })
            });
        if let Err(e) = done {
            self.put_back(&origin, before);
            return Err(e);
        }
        let mut st = self.lock();
        st.saved = Some(settings);
        st.down.retain(|f| !features.contains(f));
        Ok(())
    }

    /// Gives `features` the key for `origin` of `key_from`, which must have one, or of the first
    /// of them, if it has one. Notes in `before` what each had there.
    fn copy_to_the_others(
        &self,
        features: &[AiFeature],
        key_from: Option<AiFeature>,
        origin: &str,
        before: &mut Vec<(AiFeature, Option<ApiKey>)>,
    ) -> Result<(), AiError> {
        let from = key_from.unwrap_or(features[0]);
        let others: Vec<_> = features.iter().copied().filter(|&f| f != from).collect();
        if others.is_empty() || origin.is_empty() {
            return Ok(());
        }
        let Some(key) = self.keys.get(from, origin).map_err(store_failed)? else {
            return match key_from {
                Some(_) => Err(AiError::new(
                    AiErrorCode::NoKey,
                    "there is no key for that address",
                )),
                None => Ok(()),
            };
        };
        for other in others {
            before.push((other, self.keys.get(other, origin).map_err(store_failed)?));
            self.keys.set(other, origin, &key).map_err(store_failed)?;
        }
        Ok(())
    }

    fn put_back(&self, origin: &str, before: Vec<(AiFeature, Option<ApiKey>)>) {
        for (feature, had) in before {
            let back = match had {
                Some(key) => self.keys.set(feature, origin, &key),
                None => self.keys.remove(feature, origin),
            };
            if back.is_err() {
                log::warn!("ai: the key of {} wasn't put back", feature.id());
            }
        }
    }

    /// Keeps `typed` for `choice`'s address; the choice itself isn't saved. K1c: only when
    /// `typed_for`, the address the page showed while the key was typed, is that address too.
    pub fn set_key(
        &self,
        feature: AiFeature,
        choice: &AiChoice,
        typed: &str,
        typed_for: &str,
    ) -> Result<(), AiError> {
        let origin = choice.checked(feature)?.origin();
        let Some(origin) = origin else {
            return Err(AiError::new(
                AiErrorCode::Unsupported,
                "this choice needs no key",
            ));
        };
        if whisper_ai::providers::origin_of(typed_for).ok().as_ref() != Some(&origin) {
            return Err(AiError::new(
                AiErrorCode::BadKey,
                "it was typed for another address; type it again",
            ));
        }
        let key = ApiKey::new(typed)
            .ok_or_else(|| AiError::new(AiErrorCode::BadKey, "that isn't an API key"))?;
        self.keys.set(feature, &origin, &key).map_err(store_failed)
    }

    /// Gives `to` the key `from` has for the address `to` runs at.
    pub fn copy_key(&self, from: AiFeature, to: AiFeature) -> Result<(), AiError> {
        let none = || AiError::new(AiErrorCode::NoKey, "there is no key for that address");
        let origin = self.choice(to).origin().ok_or_else(none)?;
        let key = self.keys.get(from, &origin).map_err(store_failed)?;
        let key = key.ok_or_else(none)?;
        self.keys.set(to, &origin, &key).map_err(store_failed)
    }

    /// Removes every key of `feature`.
    pub fn clear_key(&self, feature: AiFeature) -> Result<(), AiError> {
        self.keys.clear(feature).map_err(store_failed)
    }

    /// Remembers whether the saved choice's server answered, for its state.
    fn seen<T>(
        &self,
        feature: AiFeature,
        choice: &AiChoice,
        result: Result<T, AiError>,
    ) -> Result<T, AiError> {
        let away = [AiErrorCode::Unreachable, AiErrorCode::Timeout];
        let down = matches!(&result, Err(e) if away.contains(&e.code));
        if self.choice(feature).origin() == choice.origin() {
            let mut st = self.lock();
            match down {
                true => st.down.insert(feature),
                false => st.down.remove(&feature),
            };
        }
        result
    }

    /// The models at `choice`'s address, saved or not.
    pub fn models(&self, feature: AiFeature, choice: &AiChoice) -> Result<Vec<AiModel>, AiError> {
        let choice = choice.checked(feature)?;
        let endpoint = self.endpoint_of(feature, &choice)?;
        let models = list_models(&endpoint, &|| false).map_err(AiError::from);
        let models = self.seen(feature, &choice, models)?;
        Ok(models
            .into_iter()
            .map(|m| AiModel {
                id: m.id,
                context_tokens: m.context_tokens,
            })
            .collect())
    }

    /// Runs `feature` once at `choice` on Whisper's own sample, never on anything of the user's.
    pub fn test(
        &self,
        feature: AiFeature,
        choice: &AiChoice,
        built_in: Option<Arc<dyn Llm>>,
    ) -> Result<AiTest, AiError> {
        let choice = choice.checked(feature)?;
        let start = Instant::now();
        let stop = || start.elapsed() >= TEST_TIME;
        let text = if choice.is_remote() {
            let endpoint = self.endpoint_of(feature, &choice)?;
            named(feature, &choice)?;
            let text = if feature.is_speech() {
                Remote::at(endpoint, &choice.provider, &choice.model)
                    .words(&test_sound(), &stop)
                    .map_err(AiError::from)
            } else {
                let model = match choice.model.as_str() {
                    "" => AGENT_MODEL,
                    m => m,
                };
                TextModel::new(endpoint, model)
                    .complete(&test_prompt(), 200, &stop)
                    .map_err(AiError::from)
            };
            self.seen(feature, &choice, text)?
        } else {
            // Let go of the lock before the model answers.
            let saved = self.saved(feature).as_ref() == Some(&choice);
            built_in_test(feature, saved, built_in)?
        };
        Ok(AiTest {
            ms: u32::try_from(start.elapsed().as_millis()).unwrap_or(u32::MAX),
            sample: text.trim().chars().take(200).collect(),
        })
    }

    /// Where `feature`'s text jobs go.
    pub fn text_plan(&self, feature: AiFeature) -> TextPlan {
        let choice = self.choice(feature);
        if !choice.is_remote() {
            return TextPlan::BuiltIn;
        }
        let ready = self
            .endpoint_of(feature, &choice)
            .and_then(|_| named(feature, &choice));
        match ready.and_then(|()| self.key(feature, &choice)) {
            Ok(key) => TextPlan::Remote { choice, key },
            Err(e) => TextPlan::Unusable(job_text(&e)),
        }
    }

    /// The queue for a feature planned as remote.
    pub fn text_queue(&self, feature: AiFeature, choice: &AiChoice) -> Result<Queue, String> {
        let endpoint = self
            .endpoint_of(feature, choice)
            .map_err(|e| job_text(&e))?;
        let ctx = choice.context_tokens.unwrap_or(UNKNOWN_CONTEXT);
        let ctx = ctx.min(UNKNOWN_CONTEXT) as usize;
        Ok(Queue::remote(TextModel::new(endpoint, &choice.model), ctx))
    }

    /// The built-in launch setting `feature` uses: the recorded one, or the user's own file.
    pub fn launch(&self, feature: AiFeature, recorded: &Recorded) -> Result<Recorded, String> {
        let choice = self.choice(feature);
        let Some(file) = &choice.gguf_path else {
            return Ok(recorded.clone());
        };
        recorded
            .with_file(std::path::Path::new(file), choice.context_tokens)
            .map_err(|e| {
                let e = AiError::new(
                    AiErrorCode::Unsupported,
                    format!("{}: {e:#}", file_name(file)),
                );
                job_text(&e)
            })
    }

    /// How much text one request of `feature` may hold. It may ask the user's server, so never call
    /// it while a dictation waits.
    pub fn text_context(&self, feature: AiFeature, recorded: &Recorded) -> anyhow::Result<u32> {
        let choice = self.choice(feature);
        let most = match feature {
            AiFeature::MeetingSummary => MOST_SUMMARY_CONTEXT,
            _ => MOST_RULESHEET_CONTEXT,
        };
        if !choice.is_remote() {
            let own = choice.gguf_path.is_some();
            let ctx = self
                .launch(feature, recorded)
                .map_err(anyhow::Error::msg)?
                .ctx_size;
            return Ok(if own { ctx.min(most) } else { ctx });
        }
        let ctx = match choice.context_tokens {
            Some(n) => n,
            None => self.ask_context(feature, &choice)?,
        };
        Ok(ctx.min(most))
    }

    fn ask_context(&self, feature: AiFeature, choice: &AiChoice) -> anyhow::Result<u32> {
        let endpoint = self
            .endpoint_of(feature, choice)
            .map_err(|e| anyhow::Error::msg(job_text(&e)))?;
        let at = (endpoint.origin(), choice.model.clone());
        if let Some(n) = self.lock().contexts.get(&at) {
            return Ok(*n);
        }
        let online = endpoint.place() == Place::Internet;
        let mut found = context_of(&endpoint, &choice.model, &|| false);
        if found.is_none() && !online {
            // Ollama tells a model's context only once it is loaded: one word loads it. A server that
            // can't answer this can't write the summary either.
            let start = Instant::now();
            TextModel::new(endpoint.clone(), &choice.model).complete(
                &test_prompt(),
                200,
                &|| start.elapsed() >= TEST_TIME,
            )?;
            found = context_of(&endpoint, &choice.model, &|| false);
        }
        // The user's own server may be restarted with another size, so only a service's is kept.
        if let (Some(n), true) = (found, online) {
            self.lock().contexts.insert(at, n);
        }
        Ok(found.unwrap_or(UNKNOWN_CONTEXT))
    }
}

/// Whether `choice` runs at Anthropic's own address.
fn is_anthropic(choice: &AiChoice) -> bool {
    let official = whisper_ai::providers::origin_of(ANTHROPIC).ok();
    choice.origin().is_some() && choice.origin() == official
}

/// Whether a remote choice names the model it needs. Speech has its services' own defaults, and the
/// agent has one at Anthropic.
fn named(feature: AiFeature, choice: &AiChoice) -> Result<(), AiError> {
    let default = feature.is_speech() || (feature == AiFeature::Agent && is_anthropic(choice));
    if choice.model.is_empty() && !default {
        return Err(AiError::new(
            AiErrorCode::ModelNotFound,
            format!("choose a model for {}", choice.service_name()),
        ));
    }
    Ok(())
}

/// Whether a picked model file is there. A share's isn't asked for (its letter may have been mapped
/// since the file was picked).
fn file_is_here(path: &str) -> bool {
    let path = std::path::Path::new(path);
    whisper_ai::llm::on_this_pc(path) && path.is_file()
}

fn file_name(path: &str) -> String {
    let name = std::path::Path::new(path).file_name();
    name.unwrap_or_default().to_string_lossy().into_owned()
}

fn test_prompt() -> Prompt {
    Prompt {
        prefix: "You tidy dictated text. Reply with the corrected sentence only.".into(),
        suffix: "um so the the office opens at nine on monday".into(),
    }
}

/// The test sound's samples: 16 kHz mono 16-bit, after its header's `data` mark.
fn test_sound() -> Vec<f32> {
    let at = TEST_SOUND
        .windows(4)
        .position(|w| w == b"data")
        .unwrap_or(0)
        + 8;
    TEST_SOUND[at..]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|b| f32::from(i16::from_le_bytes(*b)) / 32768.0)
        .collect()
}

fn built_in_test(
    feature: AiFeature,
    saved: bool,
    llm: Option<Arc<dyn Llm>>,
) -> Result<String, AiError> {
    let unsupported = |why: &str| AiError::new(AiErrorCode::Unsupported, why);
    let prio = priority(feature)
        .ok_or_else(|| unsupported("the built-in speech models are tested by dictating"))?;
    if !saved {
        return Err(unsupported("save this choice first, then test it"));
    }
    let llm = llm.ok_or_else(|| unsupported("the built-in models can't run here"))?;
    let job = llm.submit(test_prompt(), prio);
    let text: String = job.tokens.iter().collect();
    match job.outcome() {
        Outcome::Done | Outcome::Truncated => Ok(text),
        Outcome::Failed(why) => {
            log::warn!("ai: the built-in {} test failed: {why}", feature.id());
            let code = match code_in(&why) {
                Some(_) => AiErrorCode::BadReply,
                None => AiErrorCode::Unreachable,
            };
            Err(AiError::new(
                code,
                "the model isn't loaded; turn work mode on and try again",
            ))
        }
        Outcome::Cancelled | Outcome::Merged => {
            Err(Error::new(Kind::Stopped, "the test was stopped").into())
        }
    }
}

/// The queue priority of a text feature's jobs; `None` for the others.
pub fn priority(feature: AiFeature) -> Option<Priority> {
    match feature {
        AiFeature::Writing => Some(Priority::Dictation),
        AiFeature::Rulesheet => Some(Priority::Rulesheet),
        AiFeature::MeetingSummary => Some(Priority::Meeting),
        _ => None,
    }
}

/// `roles` with the model files the user picked in place of the recorded ones, for the models page.
/// A file that can't be used is still named, as not there.
pub fn with_files(mut roles: Roles) -> Roles {
    for (feature, r) in [
        (AiFeature::Writing, &mut roles.dictation),
        (AiFeature::MeetingSummary, &mut roles.meeting),
    ] {
        if let Some(file) = choice(feature).gguf_path {
            *r = ai().launch(feature, r).unwrap_or_else(|_| Recorded {
                model: file,
                draft: None,
                ..r.clone()
            });
        }
    }
    roles
}

/// The name of the model that writes, for a kept dictation's note of what made it.
pub fn writing_model(recorded: &Recorded) -> String {
    let choice = choice(AiFeature::Writing);
    match (&choice.gguf_path, choice.is_remote()) {
        (_, true) => choice.model,
        (Some(file), _) => file_name(file),
        _ => recorded.model.clone(),
    }
}

/// Whether the model files a built-in text feature needs are here. The speech models have their own
/// rows on the models page.
fn built_in_present(feature: AiFeature) -> bool {
    let role = match feature {
        AiFeature::Writing => Role::Dictation,
        AiFeature::Rulesheet | AiFeature::MeetingSummary => Role::Meeting,
        _ => return true,
    };
    Roles::load().is_ok_and(|roles| {
        let dir = whisper_ai::models::models_dir();
        crate::meeting::models::text_model_present(roles.get(role), &dir)
    })
}

/// At start, on its own thread, once whisper.db is open: the user's yeses, then the settings file's
/// choices. While another program holds the file nothing is loaded, and it is tried again.
pub fn start(app: &AppHandle, db: &Db) {
    ai().load_consents(|key| db.read_setting(key));
    let saved = loop {
        match crate::settings::read_settings(app) {
            Some(settings) => break settings.ai,
            None => std::thread::sleep(LOAD_AGAIN),
        }
    };
    ai().load(saved);
    changed(app);
    if crate::settings::take_speech_back() {
        use crate::notices::{Notice, NoticeCode, NoticeSource};
        let notice = Notice::new(NoticeCode::SpeechOnThisPc, NoticeSource::SpeechPlace);
        crate::notices::raise_without_overlay(app, notice);
    }
    crate::settings::clean_kept_copies_once(db);
}

/// Puts a change in place for the next job, then tells the windows.
pub fn changed(app: &AppHandle) {
    #[cfg(windows)]
    crate::meeting::models::apply_ai_choice();
    let _ = app.emit(CHANGED, ());
}

/// The page's view of everything.
pub fn config() -> AiConfig {
    ai().config(&built_in_present)
}

/// One feature's row of `config`.
pub fn info(feature: AiFeature) -> AiFeatureInfo {
    ai().info(feature, &built_in_present)
}

#[cfg(test)]
mod tests;
