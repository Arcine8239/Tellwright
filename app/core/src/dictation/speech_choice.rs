//! Where the three speech features run, as the user chose it (`crate::ai_config`): live words, the
//! final pass and meeting speech. What isn't built in is resolved again for every take and every
//! meeting, so a changed key, address or model counts at once, and nothing is sent to an address the
//! user has left. Nothing here falls back from one place to the other.

use super::session::Budget;
use crate::ai_config::{self, AiFeature, AiSource};
use std::sync::atomic::AtomicBool;
use std::time::Duration;
use tauri::AppHandle;
use whisper_ai::meeting::asr::{MeetingSpeech, RemoteMeeting, Segment};
use whisper_ai::providers::Place;
use whisper_ai::speech::final_pass::Decode;
use whisper_ai::speech::remote::{Remote, Retry};

/// The event a changed choice sends.
pub(crate) const CHANGED: &str = ai_config::CHANGED;

/// How long Enter may wait for a chosen address before the live words stand. Longer than for the
/// pass on this PC (`Budget::DEFAULT`): the audio has to travel, and the user picked the service for
/// its text. A ceiling, never a delay; an address that can't be reached fails sooner.
pub(crate) const ADDRESS_BUDGET: Budget = Budget {
    ceiling_short: Duration::from_secs(8),
    ceiling_long: Duration::from_secs(12),
    light_short: Budget::DEFAULT.light_short,
    light_long: Budget::DEFAULT.light_long,
};

/// Requests at once for a meeting on an online service. A server on the user's own PC or network
/// gets one at a time.
const ONLINE_REQUESTS: usize = 3;

/// Whether live words come (the default), or a take is only recorded for the final pass.
pub(crate) fn live_words() -> bool {
    ai_config::choice(AiFeature::LiveSpeech).source != AiSource::Off
}

fn at_an_address(feature: AiFeature) -> bool {
    matches!(
        ai_config::choice(feature).source,
        AiSource::LocalServer | AiSource::Online
    )
}

/// Whether the final pass runs at an address, not on the built-in model.
pub(crate) fn final_speech_at_an_address() -> bool {
    at_an_address(AiFeature::FinalSpeech)
}

/// What dictation has to load for: a change of anything else is read at the next take.
pub(crate) fn dictation_choice() -> (bool, bool) {
    (live_words(), final_speech_at_an_address())
}

/// `feature`'s address with its key and model, and whether it is on the internet; an error in words
/// for the user when it can't be used, or is no longer chosen.
fn address(feature: AiFeature) -> anyhow::Result<(Remote, bool)> {
    let provider = ai_config::choice(feature).provider;
    match ai_config::endpoint(feature) {
        Ok(Some((endpoint, model))) => {
            let online = endpoint.place() == Place::Internet;
            Ok((Remote::at(endpoint, &provider, &model), online))
        }
        Ok(None) => anyhow::bail!("the speech setting was changed meanwhile"),
        Err(e) => anyhow::bail!(e
            .detail
            .unwrap_or_else(|| "the chosen speech service isn't set up".into())),
    }
}

/// The final pass's decoder at the chosen address.
pub(crate) struct ChosenAddress;

impl Decode for ChosenAddress {
    fn decode(&mut self, pcm: &[f32]) -> anyhow::Result<String> {
        self.decode_until(pcm, &AtomicBool::new(false))
    }

    fn decode_until(&mut self, pcm: &[f32], closed: &AtomicBool) -> anyhow::Result<String> {
        let (remote, _) = address(AiFeature::FinalSpeech)?;
        // Dictation is English, as its built-in models are.
        remote.with_language("en").decode_until(pcm, closed)
    }
}

/// Whether meeting speech runs at an address, not on the built-in model.
pub(crate) fn meeting_speech_at_an_address() -> bool {
    at_an_address(AiFeature::MeetingSpeech)
}

/// Meeting speech at the chosen address. It stops when the choice changes under it.
pub(crate) struct ChosenMeeting;

impl MeetingSpeech for ChosenMeeting {
    fn tracks(
        &self,
        mic: &[f32],
        call: &[f32],
        live: &dyn Fn() -> bool,
    ) -> anyhow::Result<(Vec<Segment>, u64)> {
        // Read before the address, so a change in between is seen as one.
        let chosen = ai_config::choice(AiFeature::MeetingSpeech);
        let (remote, online) = address(AiFeature::MeetingSpeech)?;
        let same = || ai_config::choice(AiFeature::MeetingSpeech) == chosen;
        let at_once = if online { ONLINE_REQUESTS } else { 1 };
        let out = RemoteMeeting::new(remote.with_retry(Retry::meeting()), at_once).tracks(
            mic,
            call,
            &|| live() && same(),
        );
        anyhow::ensure!(
            same(),
            "the meeting speech setting was changed while it was being written down"
        );
        out
    }
}

/// Tells the user the final pass gave no words and the live ones stand (`trouble`), or takes that
/// notice down once a pass answers. Never on the overlay: the draft is on it.
pub(crate) fn tell(app: &AppHandle, trouble: Option<&str>) {
    use crate::notices::{Notice, NoticeCode, NoticeLevel, NoticeSource};
    match trouble {
        Some(why) => {
            let mut notice = Notice::new(NoticeCode::TranscriptionFailed, NoticeSource::Accuracy)
                .with_detail(format!("{}. The live words were kept.", sentence(why)));
            // There is a result, only not the one the user set up.
            notice.level = NoticeLevel::Warning;
            crate::notices::raise_without_overlay(app, notice);
        }
        None => crate::notices::clear_matching(
            app,
            NoticeSource::Accuracy,
            Some(NoticeCode::TranscriptionFailed),
        ),
    }
}

/// `why` with a capital first letter.
fn sentence(why: &str) -> String {
    let mut c = why.chars();
    c.next()
        .map(|f| f.to_uppercase().chain(c).collect())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_chosen_address_gets_longer_than_the_built_in_pass_and_never_a_delay() {
        for words in [1, 15, 27, 40, 500] {
            assert!(ADDRESS_BUDGET.at(words) > Budget::DEFAULT.at(words));
            assert!(ADDRESS_BUDGET.at(words) <= Duration::from_secs(12));
        }
        assert_eq!(sentence("the server is off"), "The server is off");
        assert_eq!(sentence(""), "");
    }
}
