//! The AI choice contract's types (v1.4), its list of services, and the rules a choice must pass.

use serde::{Deserialize, Serialize};
use specta::Type;
use whisper_ai::providers::{origin_of, place_of_url, Error, Kind, Place};

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, Type,
)]
#[serde(rename_all = "snake_case")]
pub enum AiFeature {
    LiveSpeech,
    FinalSpeech,
    Writing,
    Rulesheet,
    MeetingSpeech,
    MeetingSummary,
    Agent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum AiSource {
    Builtin,
    LocalServer,
    Online,
    Off,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum AiApi {
    Openai,
    Anthropic,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Type)]
pub struct AiPrice {
    pub input_per_mtok: f64,
    pub output_per_mtok: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct AiChoice {
    pub source: AiSource,
    pub provider: String,
    pub api: AiApi,
    pub base_url: String,
    pub model: String,
    pub gguf_path: Option<String>,
    pub context_tokens: Option<u32>,
    pub price: Option<AiPrice>,
    pub allow_http: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Type)]
pub struct AiSettings {
    pub live_speech: AiChoice,
    pub final_speech: AiChoice,
    pub writing: AiChoice,
    pub rulesheet: AiChoice,
    pub meeting_speech: AiChoice,
    pub meeting_summary: AiChoice,
    pub agent: AiChoice,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum AiState {
    Ready,
    NeedsKey,
    NeedsModel,
    Off,
    NotAvailable,
    Unreachable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct AiRunsOn {
    pub local: bool,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct AiFeatureInfo {
    pub feature: AiFeature,
    pub choice: AiChoice,
    pub sources: Vec<AiSource>,
    pub state: AiState,
    pub has_key: bool,
    pub key_from_env: bool,
    pub not_tested: bool,
    pub runs_on: AiRunsOn,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct AiProvider {
    pub id: String,
    pub name: String,
    pub source: AiSource,
    pub api: AiApi,
    pub base_url: String,
    pub text: bool,
    pub speech: bool,
    pub needs_key: bool,
    pub can_list_models: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct AiConfig {
    pub features: Vec<AiFeatureInfo>,
    pub providers: Vec<AiProvider>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct AiModel {
    pub id: String,
    pub context_tokens: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct AiTest {
    pub ms: u32,
    pub sample: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum AiErrorCode {
    NoKey,
    BadKey,
    BadAddress,
    InsecureAddress,
    NotConfirmed,
    /// The saved choices aren't loaded yet: ask again in a moment.
    NotReady,
    KeyStore,
    Unreachable,
    Timeout,
    RateLimited,
    ModelNotFound,
    Unsupported,
    BadReply,
}

/// Safe to show and log: `detail` is Whisper's own words, a host name or a status.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct AiError {
    pub code: AiErrorCode,
    pub detail: Option<String>,
}

impl AiError {
    pub fn new(code: AiErrorCode, detail: impl Into<String>) -> AiError {
        AiError {
            code,
            detail: Some(detail.into()),
        }
    }
}

impl From<Error> for AiError {
    fn from(e: Error) -> AiError {
        let code = match e.kind {
            Kind::NoKey => AiErrorCode::NoKey,
            Kind::BadKey => AiErrorCode::BadKey,
            Kind::BadAddress => AiErrorCode::BadAddress,
            Kind::InsecureAddress => AiErrorCode::InsecureAddress,
            Kind::NotConfirmed => AiErrorCode::NotConfirmed,
            Kind::KeyStore => AiErrorCode::KeyStore,
            Kind::Unreachable => AiErrorCode::Unreachable,
            Kind::Timeout => AiErrorCode::Timeout,
            Kind::RateLimited | Kind::OutOfQuota => AiErrorCode::RateLimited,
            Kind::ModelNotFound => AiErrorCode::ModelNotFound,
            Kind::TooLong | Kind::Unsupported => AiErrorCode::Unsupported,
            Kind::Refused | Kind::BadReply | Kind::Stopped => AiErrorCode::BadReply,
        };
        AiError::new(code, e.detail)
    }
}

impl AiFeature {
    pub const ALL: [AiFeature; 7] = [
        AiFeature::LiveSpeech,
        AiFeature::FinalSpeech,
        AiFeature::Writing,
        AiFeature::Rulesheet,
        AiFeature::MeetingSpeech,
        AiFeature::MeetingSummary,
        AiFeature::Agent,
    ];

    /// The id in settings, the key store and the consent list.
    pub fn id(self) -> &'static str {
        match self {
            AiFeature::LiveSpeech => "live_speech",
            AiFeature::FinalSpeech => "final_speech",
            AiFeature::Writing => "writing",
            AiFeature::Rulesheet => "rulesheet",
            AiFeature::MeetingSpeech => "meeting_speech",
            AiFeature::MeetingSummary => "meeting_summary",
            AiFeature::Agent => "agent",
        }
    }

    pub fn sources(self) -> Vec<AiSource> {
        match self {
            // Speech runs on this PC only: audio is never sent anywhere.
            AiFeature::LiveSpeech => vec![AiSource::Builtin, AiSource::Off],
            AiFeature::FinalSpeech | AiFeature::MeetingSpeech => vec![AiSource::Builtin],
            AiFeature::Agent => vec![AiSource::LocalServer, AiSource::Online],
            _ => vec![AiSource::Builtin, AiSource::LocalServer, AiSource::Online],
        }
    }

    pub fn is_speech(self) -> bool {
        use AiFeature::{FinalSpeech, LiveSpeech, MeetingSpeech};
        matches!(self, LiveSpeech | FinalSpeech | MeetingSpeech)
    }

    /// Writing, rulesheet and summaries: the features a picked model file can serve.
    pub fn takes_a_file(self) -> bool {
        !self.is_speech() && self != AiFeature::Agent
    }

    /// Today's behaviour.
    pub fn default_choice(self) -> AiChoice {
        let mut choice = AiChoice::of(AiSource::Builtin);
        if self == AiFeature::Agent {
            choice.source = AiSource::Online;
            choice.provider = "anthropic".into();
            choice.api = AiApi::Anthropic;
        }
        choice
    }

    /// What a broken or unconfirmed choice runs as: never online.
    pub fn safe_choice(self) -> AiChoice {
        AiChoice::of(match self {
            AiFeature::Agent => AiSource::Off,
            _ => AiSource::Builtin,
        })
    }
}

impl AiChoice {
    fn of(source: AiSource) -> AiChoice {
        AiChoice {
            source,
            provider: String::new(),
            api: AiApi::Openai,
            base_url: String::new(),
            model: String::new(),
            gguf_path: None,
            context_tokens: None,
            price: None,
            allow_http: false,
        }
    }

    /// Whether it runs on a server the user picked.
    pub fn is_remote(&self) -> bool {
        matches!(self.source, AiSource::LocalServer | AiSource::Online)
    }

    fn preset(&self) -> Option<AiProvider> {
        presets()
            .into_iter()
            .find(|p| p.id == self.provider && p.source == self.source)
    }

    /// The address requests go to: the choice's own, or its service's.
    pub fn address(&self) -> String {
        match self.base_url.as_str() {
            "" => self.preset().map(|p| p.base_url).unwrap_or_default(),
            url => url.to_string(),
        }
    }

    /// `scheme://host:port` of a remote choice's address.
    pub fn origin(&self) -> Option<String> {
        self.is_remote().then(|| origin_of(&self.address()).ok())?
    }

    pub fn place(&self) -> Option<Place> {
        self.is_remote()
            .then(|| place_of_url(&self.address()).ok())?
    }

    /// The service's name, only at its own address: anywhere else it is the host that is told.
    pub fn service_name(&self) -> String {
        let own = self
            .preset()
            .filter(|p| !p.base_url.is_empty() && origin_of(&p.base_url).ok() == self.origin());
        own.map(|p| p.name)
            .or_else(|| whisper_ai::providers::host_of(&self.address()))
            .unwrap_or_default()
    }

    pub fn needs_key(&self) -> bool {
        self.preset().is_some_and(|p| p.needs_key)
    }

    /// The choice as `feature` may keep it, or why it can't. Whatever doesn't belong to its source
    /// is dropped; the page's `allow_http` is never believed.
    pub fn checked(&self, feature: AiFeature) -> Result<AiChoice, AiError> {
        let unsupported = |why: &str| AiError::new(AiErrorCode::Unsupported, why);
        let repaired_agent = feature == AiFeature::Agent && self.source == AiSource::Off;
        if !feature.sources().contains(&self.source) && !repaired_agent {
            return Err(unsupported("this feature can't run there"));
        }
        let context_tokens = self.context_tokens;
        if context_tokens.is_some_and(|n| n < 2048) {
            return Err(unsupported(
                "Tellwright needs a model that reads at least 2048 tokens",
            ));
        }
        if !self.is_remote() {
            let file = self.gguf_path.as_deref().map(str::trim);
            let file = file.filter(|p| !p.is_empty() && feature.takes_a_file());
            // From its text alone: nothing on a network path is ever looked at.
            if file.is_some_and(|f| !whisper_ai::llm::names_a_drive(std::path::Path::new(f))) {
                return Err(unsupported(whisper_ai::llm::NOT_ON_THIS_PC));
            }
            return Ok(AiChoice {
                gguf_path: file.map(str::to_string),
                context_tokens: context_tokens.filter(|_| file.is_some()),
                ..AiChoice::of(self.source)
            });
        }
        let preset = self
            .preset()
            .filter(|p| {
                if feature.is_speech() {
                    p.speech
                } else {
                    p.text
                }
            })
            .ok_or_else(|| unsupported("this service can't run this feature"))?;
        let api = if preset.id == "custom" {
            self.api
        } else {
            preset.api
        };
        if feature.is_speech() && api != AiApi::Openai {
            return Err(unsupported("this service can't run this feature"));
        }
        let typed = self.base_url.trim().trim_end_matches('/');
        let base_url = if typed == preset.base_url { "" } else { typed };
        let model = self.model.trim();
        if model.len() > 300 || model.chars().any(char::is_control) {
            return Err(unsupported("that isn't a model name"));
        }
        let counts = |n: f64| n.is_finite() && n > 0.0;
        let price = self.price.filter(|p| {
            feature == AiFeature::Agent && counts(p.input_per_mtok) && counts(p.output_per_mtok)
        });
        let choice = AiChoice {
            provider: preset.id,
            api,
            base_url: base_url.to_string(),
            model: model.to_string(),
            context_tokens,
            price,
            ..AiChoice::of(self.source)
        };
        origin_of(&choice.address())?;
        Ok(choice)
    }
}

impl Default for AiSettings {
    fn default() -> Self {
        AiSettings::from_fn(AiFeature::default_choice)
    }
}

impl AiSettings {
    pub fn from_fn(mut choice: impl FnMut(AiFeature) -> AiChoice) -> AiSettings {
        AiSettings {
            live_speech: choice(AiFeature::LiveSpeech),
            final_speech: choice(AiFeature::FinalSpeech),
            writing: choice(AiFeature::Writing),
            rulesheet: choice(AiFeature::Rulesheet),
            meeting_speech: choice(AiFeature::MeetingSpeech),
            meeting_summary: choice(AiFeature::MeetingSummary),
            agent: choice(AiFeature::Agent),
        }
    }

    /// Whether `stored`, a settings file's `ai` block, has every feature's choice whole.
    pub fn whole_in(stored: &serde_json::Value) -> bool {
        AiFeature::ALL.iter().all(|feature| {
            stored
                .get(feature.id())
                .is_some_and(|block| AiChoice::deserialize(block).is_ok())
        })
    }

    pub fn get(&self, feature: AiFeature) -> &AiChoice {
        match feature {
            AiFeature::LiveSpeech => &self.live_speech,
            AiFeature::FinalSpeech => &self.final_speech,
            AiFeature::Writing => &self.writing,
            AiFeature::Rulesheet => &self.rulesheet,
            AiFeature::MeetingSpeech => &self.meeting_speech,
            AiFeature::MeetingSummary => &self.meeting_summary,
            AiFeature::Agent => &self.agent,
        }
    }

    pub fn set(&mut self, feature: AiFeature, choice: AiChoice) {
        *match feature {
            AiFeature::LiveSpeech => &mut self.live_speech,
            AiFeature::FinalSpeech => &mut self.final_speech,
            AiFeature::Writing => &mut self.writing,
            AiFeature::Rulesheet => &mut self.rulesheet,
            AiFeature::MeetingSpeech => &mut self.meeting_speech,
            AiFeature::MeetingSummary => &mut self.meeting_summary,
            AiFeature::Agent => &mut self.agent,
        } = choice;
    }
}

/// Never fails, so one bad block can't cost the user their other settings: a missing block is
/// today's default, an unknown or broken one the safe choice.
impl<'de> Deserialize<'de> for AiSettings {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let stored = serde_json::Value::deserialize(d)?;
        Ok(AiSettings::from_fn(|feature| {
            match stored.get(feature.id()) {
                None if stored.is_object() => feature.default_choice(),
                None => feature.safe_choice(),
                Some(block) => serde_json::from_value::<AiChoice>(block.clone())
                    .ok()
                    .and_then(|c| c.checked(feature).ok())
                    .unwrap_or_else(|| feature.safe_choice()),
            }
        }))
    }
}

/// Whether `stored`, a settings file's `ai` block, has a speech feature at an address.
pub fn speech_was_elsewhere(stored: &serde_json::Value) -> bool {
    AiFeature::ALL.iter().filter(|f| f.is_speech()).any(|f| {
        let source = stored.get(f.id()).and_then(|block| block.get("source"));
        matches!(
            source.and_then(|s| s.as_str()),
            Some("local_server" | "online")
        )
    })
}

/// The services Whisper knows. The page shows these and holds no address of its own.
pub fn presets() -> Vec<AiProvider> {
    use AiApi::{Anthropic, Openai};
    use AiSource::{LocalServer, Online};
    [
        (
            "openai",
            "OpenAI",
            Online,
            Openai,
            "https://api.openai.com/v1",
            true,
        ),
        (
            "anthropic",
            "Anthropic",
            Online,
            Anthropic,
            "https://api.anthropic.com/v1",
            false,
        ),
        (
            "gemini",
            "Google Gemini",
            Online,
            Openai,
            "https://generativelanguage.googleapis.com/v1beta/openai",
            false,
        ),
        (
            "openrouter",
            "OpenRouter",
            Online,
            Openai,
            "https://openrouter.ai/api/v1",
            false,
        ),
        (
            "groq",
            "Groq",
            Online,
            Openai,
            "https://api.groq.com/openai/v1",
            true,
        ),
        (
            "mistral",
            "Mistral",
            Online,
            Openai,
            "https://api.mistral.ai/v1",
            true,
        ),
        (
            "deepseek",
            "DeepSeek",
            Online,
            Openai,
            "https://api.deepseek.com/v1",
            false,
        ),
        ("custom", "Another service", Online, Openai, "", true),
        (
            "ollama",
            "Ollama",
            LocalServer,
            Openai,
            "http://localhost:11434/v1",
            false,
        ),
        (
            "lm_studio",
            "LM Studio",
            LocalServer,
            Openai,
            "http://localhost:1234/v1",
            false,
        ),
        (
            "llama_cpp",
            "llama.cpp",
            LocalServer,
            Openai,
            "http://localhost:8080/v1",
            false,
        ),
        (
            "vllm",
            "vLLM",
            LocalServer,
            Openai,
            "http://localhost:8000/v1",
            false,
        ),
        ("custom", "Another server", LocalServer, Openai, "", true),
    ]
    .into_iter()
    .map(|(id, name, source, api, base_url, speech)| AiProvider {
        id: id.into(),
        name: name.into(),
        source,
        api,
        base_url: base_url.into(),
        text: true,
        speech,
        needs_key: source == Online && id != "custom",
        can_list_models: true,
    })
    .collect()
}
