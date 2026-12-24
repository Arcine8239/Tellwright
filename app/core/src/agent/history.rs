//! d264 chat: the earlier turns of a thread that go to the sidecar with a follow-up message. The core
//! cuts them to a character budget of their own (`MAX_HISTORY_CHARS`, apart from the 16,000-character
//! cap on one message) before they are sent, and says whether older turns were left out. By
//! characters, never bytes: a thread in another script must not get a third of the room.
//! The sidecar keeps the same cap (`app/ai/agent/src/history.ts`), so the two agree.

use super::protocol::HistoryTurn;

/// The most characters of earlier turns (every user line and answer, counted by code points) one job
/// carries. Apart from `host::MAX_JOB_CHARS`, which limits one message.
pub const MAX_HISTORY_CHARS: usize = 6_000;

/// d268: the line the core puts above a reply when `cap` left something out. The core says it, not
/// the model, and it is taken off again before the reply goes back as history.
pub const CUT_LINE: &str = "Older messages in this chat were left out of this reply.";

/// The newest turns that fit `max` characters, oldest first, and whether older ones were left out. A turn
/// is kept whole or not at all; a single turn alone over the cap is cut from its start so its newest
/// part stays (the end of its answer first, then as much of the user line as is left).
pub fn cap(turns: Vec<HistoryTurn>, max: usize) -> (Vec<HistoryTurn>, bool) {
    let mut kept: Vec<HistoryTurn> = Vec::new();
    let mut used = 0usize;
    for t in turns.into_iter().rev() {
        let n = t.user.chars().count() + t.answer.chars().count();
        if used + n <= max {
            used += n;
            kept.push(t);
            continue;
        }
        if kept.is_empty() {
            // Only one turn fits and it is too long: the end of its answer, then what is left of the user line.
            let answer = tail(&t.answer, max);
            let room = max - answer.chars().count();
            let user = if room > 0 {
                tail(&t.user, room)
            } else {
                String::new()
            };
            kept.push(HistoryTurn { user, answer });
        }
        kept.reverse();
        return (kept, true);
    }
    kept.reverse();
    (kept, false)
}

/// The last `n` characters of `s`.
fn tail(s: &str, n: usize) -> String {
    let len = s.chars().count();
    s.chars().skip(len.saturating_sub(n)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn turn(user: &str, answer: &str) -> HistoryTurn {
        HistoryTurn {
            user: user.into(),
            answer: answer.into(),
        }
    }

    #[test]
    fn the_budget_is_6000_characters() {
        assert_eq!(MAX_HISTORY_CHARS, 6_000);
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

    /// The cap counts characters, not bytes: 3 000 two-byte characters are 3 000 characters.
    #[test]
    fn the_cap_counts_characters_not_bytes() {
        let user = "é".repeat(3_000);
        let answer = "ü".repeat(3_000);
        let t = vec![turn(&user, &answer)];
        assert_eq!(cap(t.clone(), MAX_HISTORY_CHARS), (t, false));
        let (_, cut) = cap(vec![turn(&user, &format!("{answer}x"))], MAX_HISTORY_CHARS);
        assert!(cut, "6 001 characters must be cut");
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
        assert!(
            ts.contains(&format!("MAX_HISTORY_CHARS = {MAX_HISTORY_CHARS}")),
            "the sidecar's history.ts and the core disagree on the cap"
        );
    }
}
