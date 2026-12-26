//! d264 chat: the earlier turns of a thread that go to the sidecar with a follow-up message, C2's
//! replayed steps included. The core cuts them to a character budget of their own (`MAX_HISTORY_CHARS`, apart from the 16,000-character
//! cap on one message) before they are sent, and says whether older turns were left out. By
//! characters, never bytes: a thread in another script must not get a third of the room.
//! The sidecar keeps the same cap (`app/ai/agent/src/history.ts`), so the two agree.

use super::protocol::HistoryTurn;

/// The most characters of earlier turns (user lines, answers and step texts, counted by code points)
/// one job carries. Apart from `host::MAX_JOB_CHARS`, which limits one message.
pub const MAX_HISTORY_CHARS: usize = 60_000;

/// What a cut page text or input ends with.
const CUT_MARK: &str = " (cut)";
/// A page text over this many characters is a long one: those are cut down to it before any is emptied.
const LONG: usize = 500;

/// d268: the line the core puts above a reply when `cap` left something out. The core says it, not
/// the model, and it is taken off again before the reply goes back as history.
pub const CUT_LINE: &str = "Older messages in this chat were left out of this reply.";

/// The turns that fit `max` characters, oldest first, and whether older ones were left out. Step page
/// texts are cut first (the long ones, then all of them), then step inputs, each oldest first. After
/// that the oldest turns go: a turn is kept whole or not at all; a single turn alone over the cap has its
/// answer and user line cut from their start so the newest part stays. A turn with steps is the job
/// being answered: it is never cut further than its page texts and inputs.
pub fn cap(mut turns: Vec<HistoryTurn>, max: usize) -> (Vec<HistoryTurn>, bool) {
    let mut over = turns.iter().map(size).sum::<usize>().saturating_sub(max);
    for keep in [LONG, 0] {
        for s in turns.iter_mut().flat_map(|t| &mut t.steps) {
            shorten(&mut s.result, keep, &mut over);
        }
    }
    for s in turns.iter_mut().flat_map(|t| &mut t.steps) {
        shorten(&mut s.input, 0, &mut over);
    }
    let mut kept: Vec<HistoryTurn> = Vec::new();
    let mut used = 0usize;
    for (older, t) in turns.into_iter().enumerate().rev() {
        let n = size(&t);
        if used + n <= max {
            used += n;
            kept.push(t);
            continue;
        }
        if kept.is_empty() && !t.steps.is_empty() {
            // The job being answered: its words, ending and titles always go in, over the cap or not.
            kept.push(t);
            return (kept, older > 0);
        }
        if kept.is_empty() {
            // Only one turn fits and it is too long: the end of its answer, then what is left of the user line.
            let words = chars(&t.user) + chars(&t.answer);
            let room = max.saturating_sub(n - words);
            let answer = tail(&t.answer, room);
            let user = tail(&t.user, room - chars(&answer));
            kept.push(HistoryTurn { user, answer, ..t });
        }
        kept.reverse();
        return (kept, true);
    }
    kept.reverse();
    (kept, false)
}

fn chars(s: &str) -> usize {
    s.chars().count()
}

/// The characters of a turn that count against the budget.
fn size(t: &HistoryTurn) -> usize {
    let of = |s: &Option<String>| s.as_deref().map_or(0, chars);
    let steps: usize = t
        .steps
        .iter()
        .map(|s| chars(&s.title) + chars(&s.status) + of(&s.input) + of(&s.result))
        .sum();
    chars(&t.user) + chars(&t.answer) + steps
}

/// Cuts `text` towards `keep` characters, only as far as `over` asks, and takes what it saved off `over`.
fn shorten(text: &mut Option<String>, keep: usize, over: &mut usize) {
    let Some(t) = text else { return };
    let (len, mark) = (chars(t), chars(CUT_MARK));
    if *over == 0 || len <= keep + mark {
        return;
    }
    let left = keep.max(len.saturating_sub(*over + mark));
    *t = t.chars().take(left).chain(CUT_MARK.chars()).collect();
    *over = over.saturating_sub(len - left - mark);
}

/// The last `n` characters of `s`.
fn tail(s: &str, n: usize) -> String {
    let len = s.chars().count();
    s.chars().skip(len.saturating_sub(n)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::protocol::HistoryStep;

    fn turn(user: &str, answer: &str) -> HistoryTurn {
        HistoryTurn {
            user: user.into(),
            answer: answer.into(),
            ..Default::default()
        }
    }

    fn step(title: &str, input: &str, result: &str) -> HistoryStep {
        HistoryStep {
            kind: "tool".into(),
            title: title.into(),
            status: "ok".into(),
            input: Some(input.into()),
            result: Some(result.into()),
        }
    }

    fn all_chars(t: &HistoryTurn) -> usize {
        let n = |s: &str| s.chars().count();
        let of = |s: &Option<String>| s.as_deref().map_or(0, n);
        n(&t.user)
            + n(&t.answer)
            + t.steps
                .iter()
                .map(|s| n(&s.title) + n(&s.status) + of(&s.input) + of(&s.result))
                .sum::<usize>()
    }

    /// C2: the job being answered keeps every title and status; long page texts go first, oldest first.
    #[test]
    fn long_page_texts_are_cut_before_anything_else_oldest_first() {
        let page = "p".repeat(2_000);
        let mut t = turn("find the price", "gave up");
        t.steps = vec![
            step("Opened the shop", "shop.example", &page),
            step("Read the page", "", &page),
            step("Read the prices", "", &page),
        ];
        let max = all_chars(&t) - 2_500;
        let (kept, cut) = cap(vec![t.clone()], max);
        assert!(!cut, "no older message was left out");
        let r: Vec<&str> = kept[0]
            .steps
            .iter()
            .map(|s| s.result.as_deref().unwrap())
            .collect();
        assert_eq!(r[0], format!("{} (cut)", "p".repeat(500)));
        assert!(
            r[1].ends_with(" (cut)") && r[1].len() < 2_000,
            "{}",
            r[1].len()
        );
        assert_eq!(r[2], page);
        assert_eq!(kept[0].steps[0].input.as_deref(), Some("shop.example"));
        assert!(all_chars(&kept[0]) <= max);

        // Far over: every page text and then every input goes, the job, its ending and the titles stay.
        let (kept, _) = cap(vec![t], 94);
        assert_eq!(
            (kept[0].user.as_str(), kept[0].answer.as_str()),
            ("find the price", "gave up")
        );
        assert_eq!(kept[0].steps.len(), 3);
        assert_eq!(kept[0].steps[2].title, "Read the prices");
        for s in &kept[0].steps {
            assert_eq!(s.result.as_deref(), Some(" (cut)"));
        }
        assert_eq!(kept[0].steps[0].input.as_deref(), Some(" (cut)"));
    }

    /// The answered job's words are never what gives way: with its titles alone over the cap they still
    /// go in.
    #[test]
    fn the_answered_jobs_words_stay_when_its_titles_alone_are_over_the_cap() {
        let mut t = turn("find the price", "gave up");
        t.steps = vec![
            step(&"a".repeat(300), "", ""),
            step(&"b".repeat(300), "", ""),
        ];
        let (kept, cut) = cap(vec![t.clone()], 100);
        assert_eq!(
            (kept[0].user.as_str(), kept[0].answer.as_str()),
            ("find the price", "gave up")
        );
        assert_eq!(kept[0].steps.len(), 2);
        assert!(!cut, "there was no older message");
        let (kept, cut) = cap(vec![turn("old", "older"), t], 100);
        assert_eq!((kept.len(), kept[0].user.as_str()), (1, "find the price"));
        assert!(cut);
    }

    #[test]
    fn the_budget_is_60000_characters() {
        assert_eq!(MAX_HISTORY_CHARS, 60_000);
        assert_ne!(MAX_HISTORY_CHARS, super::super::host::MAX_JOB_CHARS);
    }

    #[test]
    fn turns_that_fit_are_all_kept_in_order_and_nothing_is_cut() {
        let t = vec![turn("a", "b"), turn("c", "d")];
        assert_eq!(cap(t.clone(), 100), (t, false));
    }

    #[test]
    fn no_history_is_no_history() {
        assert_eq!(cap(vec![], 100), (vec![], false));
    }

    #[test]
    fn the_oldest_turns_go_first_and_the_cut_is_reported() {
        let t = vec![turn("old", "old answer"), turn("new", "new answer")];
        // "new" + "new answer" is 3 + 10 = 13 characters; with 15 only the newest fits.
        let (kept, cut) = cap(t, 15);
        assert_eq!(kept, vec![turn("new", "new answer")]);
        assert!(cut);
    }

    #[test]
    fn a_turn_is_kept_whole_or_not_at_all_when_others_are_newer() {
        let t = vec![turn("u1", "aaaaaaaaaa"), turn("u2", "bb")];
        // 12 + 4 = 16 characters; 10 leaves room for the newest only.
        let (kept, cut) = cap(t, 10);
        assert_eq!(kept, vec![turn("u2", "bb")]);
        assert!(cut);
    }

    #[test]
    fn exactly_the_budget_is_not_a_cut() {
        let t = vec![turn("ab", "cd")];
        assert_eq!(cap(t.clone(), 4), (t, false));
    }

    #[test]
    fn one_turn_over_the_budget_keeps_the_end_of_its_answer() {
        let (kept, cut) = cap(vec![turn("question", "0123456789")], 6);
        assert_eq!(kept, vec![turn("", "456789")]);
        assert!(cut);
    }

    #[test]
    fn one_long_turn_with_room_left_keeps_the_end_of_the_user_line_too() {
        let (kept, cut) = cap(vec![turn("question", "0123456789")], 12);
        assert_eq!(kept, vec![turn("on", "0123456789")]);
        assert!(cut);
    }

    /// The cap counts characters, not bytes: a budget of two-byte characters fits.
    #[test]
    fn the_cap_counts_characters_not_bytes() {
        let user = "é".repeat(MAX_HISTORY_CHARS / 2);
        let answer = "ü".repeat(MAX_HISTORY_CHARS / 2);
        let t = vec![turn(&user, &answer)];
        assert_eq!(cap(t.clone(), MAX_HISTORY_CHARS), (t, false));
        let (_, cut) = cap(vec![turn(&user, &format!("{answer}x"))], MAX_HISTORY_CHARS);
        assert!(cut, "one character over must be cut");
    }

    /// A character outside the BMP is one character, and a cut never splits it.
    #[test]
    fn an_astral_character_is_one_character_and_is_never_split() {
        let (kept, cut) = cap(vec![turn("", "a😀b😀")], 3);
        assert_eq!(kept, vec![turn("", "😀b😀")]);
        assert!(cut);
    }

    #[test]
    fn the_core_cap_is_the_sidecars_cap() {
        let ts = std::fs::read_to_string(
            std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../ai/agent/src/history.ts"),
        )
        .unwrap();
        // TypeScript may spell the number 60_000.
        let sidecar = ts
            .split("const MAX_HISTORY_CHARS = ")
            .nth(1)
            .and_then(|rest| rest.split(';').next())
            .map(|n| n.replace('_', ""));
        assert_eq!(
            sidecar,
            Some(MAX_HISTORY_CHARS.to_string()),
            "the sidecar's history.ts and the core disagree on the cap"
        );
    }
}
