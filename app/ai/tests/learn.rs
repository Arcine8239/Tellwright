//! D1-LEARN unit tests: the weekly rulesheet fold and naming a mode from context.
//! The model is a scripted fake; the real-model suite is `learn_models.rs`.

use chrono::{DateTime, Duration, TimeZone, Utc};
use std::collections::HashMap;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use whisper_ai::clock::Clock;
use whisper_ai::learn::{condense_week, fold, mode_from_context, RuleChange};
use whisper_ai::llm::{JobHandle, Llm, Outcome, Priority, Prompt, MAX_REPLY_TOKENS};
use whisper_ai::store::{Comment, Store};
use whisper_ai::tokens;

/// The plan's smallest context; the app passes the recorded ctx_size (planner #21).
const CTX: usize = 4096;

// ---------- fakes ----------

#[derive(Default)]
struct FakeStore {
    comments: Mutex<HashMap<String, Vec<Comment>>>,
    sheets: Mutex<HashMap<String, String>>,
    sets: Mutex<Vec<(String, String)>>,
}

impl FakeStore {
    fn with(mode: &str, sheet: &str, comments: Vec<Comment>) -> FakeStore {
        let s = FakeStore::default();
        s.comments.lock().unwrap().insert(mode.into(), comments);
        s.sheets.lock().unwrap().insert(mode.into(), sheet.into());
        s
    }
    fn sheet(&self, mode: &str) -> String {
        self.sheets
            .lock()
            .unwrap()
            .get(mode)
            .cloned()
            .unwrap_or_default()
    }
    fn set_calls(&self) -> usize {
        self.sets.lock().unwrap().len()
    }
}

impl Store for FakeStore {
    fn comments(&self, mode: &str) -> anyhow::Result<Vec<Comment>> {
        Ok(self
            .comments
            .lock()
            .unwrap()
            .get(mode)
            .cloned()
            .unwrap_or_default())
    }
    fn add_comment(&self, mode: &str, c: Comment) -> anyhow::Result<()> {
        self.comments
            .lock()
            .unwrap()
            .entry(mode.into())
            .or_default()
            .push(c);
        Ok(())
    }
    fn rulesheet(&self, mode: &str) -> anyhow::Result<String> {
        Ok(self.sheet(mode))
    }
    fn set_rulesheet(&self, mode: &str, text: &str) -> anyhow::Result<()> {
        self.sets.lock().unwrap().push((mode.into(), text.into()));
        self.sheets.lock().unwrap().insert(mode.into(), text.into());
        Ok(())
    }
}

struct FixedClock(DateTime<Utc>);

impl Clock for FixedClock {
    fn now(&self) -> DateTime<Utc> {
        self.0
    }
}

/// Returns canned replies in order (the last one repeats once they run out) and records every request.
struct ScriptedLlm {
    replies: Vec<String>,
    calls: Mutex<Vec<(Prompt, Priority)>>,
}

impl ScriptedLlm {
    fn new(replies: &[&str]) -> ScriptedLlm {
        ScriptedLlm {
            replies: replies.iter().map(|r| r.to_string()).collect(),
            calls: Mutex::new(Vec::new()),
        }
    }
    fn calls(&self) -> Vec<(Prompt, Priority)> {
        self.calls.lock().unwrap().clone()
    }
}

impl Llm for ScriptedLlm {
    fn submit(&self, prompt: Prompt, prio: Priority) -> JobHandle {
        let mut calls = self.calls.lock().unwrap();
        let n = calls.len();
        calls.push((prompt, prio));
        let reply = self
            .replies
            .get(n)
            .or(self.replies.last())
            .cloned()
            .unwrap_or_default();
        let (tx, rx) = crossbeam_channel::unbounded();
        // A reply "FAIL: why" is a job that failed (server down, error event); no tokens.
        if let Some(why) = reply.strip_prefix("FAIL:") {
            let (end, outcome) = crossbeam_channel::bounded(1);
            end.send(Outcome::Failed(why.trim().into())).unwrap();
            return JobHandle {
                tokens: rx,
                cancel: Arc::new(AtomicBool::new(false)),
                outcome,
            };
        }
        // Stream it in a few pieces, as the real queue does token by token.
        let mut rest = reply.as_str();
        while !rest.is_empty() {
            let cut = rest
                .char_indices()
                .nth(7)
                .map(|(i, _)| i)
                .unwrap_or(rest.len());
            tx.send(rest[..cut].to_string()).unwrap();
            rest = &rest[cut..];
        }
        drop(tx);
        JobHandle::done(rx, Arc::new(AtomicBool::new(false)))
    }
    fn prefill(&self, _prefix: &str) {}
}

fn now() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 11, 29, 12, 0, 0).unwrap()
}

fn comment(days_ago: i64, draft: &str, text: &str) -> Comment {
    Comment {
        at: now() - Duration::days(days_ago),
        draft: draft.into(),
        text: text.into(),
    }
}

fn text_of(p: &Prompt) -> String {
    format!("{}\n{}", p.prefix, p.suffix)
}

/// A fresh log folder for one test (the app passes docs_dir()/rulesheet/.log).
fn logs() -> std::path::PathBuf {
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("whisper-learn-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

// ---------- condense_week ----------

#[test]
fn condense_in_batches() {
    let draft = "Hi team, here is the update on the quarterly report. ".repeat(6);
    let comments: Vec<Comment> = (0..120)
        .map(|i| {
            comment(
                6 - (i as i64) / 20,
                &draft,
                &format!("comment number {i:03} about tone: never use bullet points"),
            )
        })
        .collect();
    let store = FakeStore::with("email", "- Keep emails short\n", comments);
    let llm = ScriptedLlm::new(&[
        "- Keep emails short\n- Use bullet points for lists",
        "- Keep emails short\n- Never use bullet points\nRemoved: Use bullet points for lists | comment number 030 about tone: never use bullet points",
    ]);

    let out = condense_week(&store, &FixedClock(now()), &llm, "email", CTX, &logs()).unwrap();

    let calls = llm.calls();
    assert!(
        calls.len() > 1,
        "120 comments must not fit one {CTX}-token request"
    );
    // Oldest first: the first request carries the week's first comment, the last its last.
    assert!(text_of(&calls[0].0).contains("comment number 000 "));
    assert!(text_of(&calls[calls.len() - 1].0).contains("comment number 119 "));
    for (p, prio) in &calls {
        assert_eq!(*prio, Priority::Rulesheet);
        // Every request leaves the model's whole reply cap free, so the revised sheet is never cut.
        let used =
            tokens::estimate(&p.prefix) + tokens::estimate(&p.suffix) + MAX_REPLY_TOKENS as usize;
        assert!(used <= CTX, "request uses {used} of {CTX} tokens");
    }
    // Every comment goes into exactly one request.
    for i in 0..120 {
        let needle = format!("comment number {i:03} ");
        let hits = calls
            .iter()
            .filter(|(p, _)| text_of(p).contains(&needle))
            .count();
        assert_eq!(hits, 1, "comment {i} sent {hits} times");
    }
    // The fold: batch 2 starts from batch 1's revision.
    assert!(calls[0].0.suffix.contains("- Keep emails short"));
    assert!(calls[1].0.suffix.contains("- Use bullet points for lists"));
    // The contradiction batch 1 added and batch 2 reversed ends as one rule.
    let RuleChange::Updated { rulesheet } = out else {
        panic!("expected Updated, got {out:?}")
    };
    assert!(rulesheet.contains("- Never use bullet points"));
    assert!(!rulesheet.contains("Use bullet points for lists"));
    assert_eq!(store.sheet("email"), rulesheet);
}

#[test]
fn condense_narrows_rule() {
    let store = FakeStore::with(
        "email",
        "- Keep emails short\n",
        vec![comment(
            2,
            "Dear Dean Smith, thanks. Best, Ana",
            "this one to the dean should be longer",
        )],
    );
    let narrowed = "- Keep emails short, except formal emails to senior staff";
    let llm = ScriptedLlm::new(&[narrowed]);

    let out = condense_week(&store, &FixedClock(now()), &llm, "email", CTX, &logs()).unwrap();

    assert_eq!(
        out,
        RuleChange::Updated {
            rulesheet: format!("{narrowed}\n")
        }
    );
    assert_eq!(store.sheet("email"), format!("{narrowed}\n"));
    let calls = llm.calls();
    assert_eq!(calls.len(), 1);
    let sent = text_of(&calls[0].0);
    assert!(sent.contains("- Keep emails short"));
    assert!(sent.contains("this one to the dean should be longer"));
    assert!(
        sent.contains("Dear Dean Smith, thanks. Best, Ana"),
        "the draft goes with its comment"
    );
}

#[test]
fn condense_removes_rule() {
    let store = FakeStore::with(
        "email",
        "- Keep emails short\n- Sign off with Cheers\n",
        vec![comment(
            1,
            "Hi Bo. Cheers, Ana",
            "stop making them short, I want full detail",
        )],
    );
    let llm = ScriptedLlm::new(&[
        "- Sign off with Cheers\nRemoved: Keep emails short | stop making them short, I want full detail",
    ]);

    let out = condense_week(&store, &FixedClock(now()), &llm, "email", CTX, &logs()).unwrap();

    let RuleChange::Updated { rulesheet } = out else {
        panic!("expected Updated, got {out:?}")
    };
    assert!(!rulesheet.contains("Keep emails short"));
    assert!(rulesheet.contains("- Sign off with Cheers"));
    assert_eq!(store.sheet("email"), rulesheet);
}

#[test]
fn only_this_weeks_comments() {
    let store = FakeStore::with(
        "email",
        "- Keep emails short\n",
        vec![
            comment(10, "old draft", "OLD comment ten days"),
            comment(8, "old draft", "OLD comment eight days"),
            comment(3, "new draft", "NEW comment three days"),
        ],
    );
    let llm = ScriptedLlm::new(&["- Keep emails short\n- Use the first name"]);
    condense_week(&store, &FixedClock(now()), &llm, "email", CTX, &logs()).unwrap();
    let calls = llm.calls();
    assert_eq!(calls.len(), 1);
    assert!(calls
        .iter()
        .all(|(p, _)| !text_of(p).contains("OLD comment")));
    assert!(text_of(&calls[0].0).contains("NEW comment three days"));

    // Only old comments: nothing to learn, and the model is never called.
    let store = FakeStore::with(
        "email",
        "- Keep emails short\n",
        vec![
            comment(8, "old draft", "OLD comment"),
            comment(30, "old draft", "OLD comment"),
        ],
    );
    let llm = ScriptedLlm::new(&["- should never be asked"]);
    let out = condense_week(&store, &FixedClock(now()), &llm, "email", CTX, &logs()).unwrap();
    assert_eq!(out, RuleChange::Unchanged);
    assert_eq!(llm.calls().len(), 0);
    assert_eq!(store.set_calls(), 0);
}

// VB H2: a failed job is an error that keeps the sheet, never a step folded from half a reply.
#[test]
fn failed_model_keeps_the_sheet() {
    let store = FakeStore::with(
        "email",
        "- Keep emails short\n",
        vec![comment(1, "Hi", "too blunt")],
    );
    let llm = ScriptedLlm::new(&["FAIL: server loading"]);
    let err = condense_week(&store, &FixedClock(now()), &llm, "email", CTX, &logs()).unwrap_err();
    assert!(format!("{err:#}").contains("server loading"), "{err:#}");
    assert_eq!(store.set_calls(), 0);
    let err =
        mode_from_context(&ScriptedLlm::new(&["FAIL: down"]), "an email", &known()).unwrap_err();
    assert!(format!("{err:#}").contains("down"), "{err:#}");
}

#[test]
fn empty_reply_keeps_old_sheet() {
    let store = FakeStore::with(
        "email",
        "- Keep emails short\n",
        vec![comment(1, "Hi", "too blunt")],
    );
    let llm = ScriptedLlm::new(&["Sure! Here is the updated rulesheet:\n```\n```\n"]);

    let out = condense_week(&store, &FixedClock(now()), &llm, "email", CTX, &logs()).unwrap();

    assert_eq!(
        out,
        RuleChange::Unchanged,
        "a reply with no rules must not wipe the sheet"
    );
    assert_eq!(store.set_calls(), 0);
    assert_eq!(store.sheet("email"), "- Keep emails short\n");
}

// Decision 26: a step that doesn't parse, more than doubles the rules, or drops a rule without
// naming the contradicting comment is rejected, and the rules stay as they were for that batch.
#[test]
fn fold_step_validated() {
    let rules = vec!["Keep emails short".to_string()];
    let batch = vec![comment(1, "Hi Bo", "sign off with Cheers")];
    let cases = [
        ("no list at all", "the reply had no rules"),
        (
            "- a\n- b\n- c\n- d\n- e\n- Keep emails short",
            "more than double",
        ),
        (
            "- Sign off with Cheers",
            "without naming a contradicting comment",
        ),
        (
            "- Sign off with Cheers\nRemoved: Keep emails short |",
            "without naming a contradicting comment",
        ),
        // Planner #33: "sign off with Cheers" says nothing general about length.
        (
            "- Sign off with Cheers\nRemoved: Keep emails short | sign off with Cheers and write more",
            "citing a comment about one case",
        ),
    ];
    for (reply, why) in cases {
        let step = fold(&ScriptedLlm::new(&[reply]), &rules, &batch).unwrap();
        assert_eq!(
            step.rules, rules,
            "{reply:?}: the rules before the step are kept"
        );
        let rejected = step
            .rejected
            .unwrap_or_else(|| panic!("{reply:?} was accepted"));
        assert!(rejected.contains(why), "{reply:?}: {rejected}");
    }
    // Accepted: kept, narrowed and explained steps.
    let ok = [
        "- Keep emails short\n- Sign off with Cheers",
        "- Keep emails short, except to the dean",
    ];
    for reply in ok {
        let step = fold(&ScriptedLlm::new(&[reply]), &rules, &batch).unwrap();
        assert_eq!(step.rejected, None, "{reply:?}");
    }
    let general = vec![comment(
        1,
        "Hi Bo",
        "always sign off with Cheers and write more",
    )];
    let reply =
        "- Sign off with Cheers\nRemoved: Keep emails short | always sign off with Cheers and write more";
    let step = fold(&ScriptedLlm::new(&[reply]), &rules, &general).unwrap();
    assert_eq!(
        step.rejected, None,
        "an explained removal on a general comment"
    );
    // A rejected step in the middle of a week: the later step starts from the rules before it.
    let store = FakeStore::with(
        "email",
        "- Keep emails short\n",
        (0..60)
            .map(|i| comment(5, &"draft text ".repeat(60), &format!("note {i:02}")))
            .collect(),
    );
    let llm = ScriptedLlm::new(&["garbage", "- Keep emails short\n- Use first names"]);
    let out = condense_week(&store, &FixedClock(now()), &llm, "email", CTX, &logs()).unwrap();
    let calls = llm.calls();
    assert!(calls.len() >= 2);
    assert!(calls[1]
        .0
        .suffix
        .contains("Current rules:\n- Keep emails short\n\n"));
    assert_eq!(
        out,
        RuleChange::Updated {
            rulesheet: "- Keep emails short\n- Use first names\n".into()
        }
    );
}

// Decision 32 (a): the old rule back with a negation added is a stated reversal, not a narrowing
// and not an unexplained drop. (c): a refused reply is re-asked once with the reason.
#[test]
fn reversal_and_one_retry() {
    let rules = vec![
        "Keep emails short".to_string(),
        "Sign off with Cheers".to_string(),
    ];
    let batch = vec![comment(1, "Hi", "stop making them short")];
    let step = fold(
        &ScriptedLlm::new(&["- Do not keep emails short
- Sign off with Cheers"]),
        &rules,
        &batch,
    )
    .unwrap();
    assert_eq!(step.rejected, None);
    assert_eq!(step.removed.len(), 1);
    assert!(step.removed[0].1.contains("reversed"), "{:?}", step.removed);

    // The model's real failure: the opposite rule with no Removed line. The retry, told why, fixes it.
    let llm = ScriptedLlm::new(&[
        "- Never cut emails down
- Sign off with Cheers",
        "- Never cut emails down
- Sign off with Cheers
Removed: Keep emails short | stop making them short",
    ]);
    let step = fold(&llm, &rules, &batch).unwrap();
    assert_eq!(step.rejected, None);
    let calls = llm.calls();
    assert_eq!(calls.len(), 2, "one retry");
    assert!(
        calls[1]
            .0
            .suffix
            .contains("Your last reply was refused: the reply dropped"),
        "{}",
        calls[1].0.suffix
    );

    // Refused twice: the rules are kept and both refusals are named.
    let llm = ScriptedLlm::new(&["- Never cut emails down
- Sign off with Cheers"]);
    let step = fold(&llm, &rules, &batch).unwrap();
    assert_eq!(step.rules, rules);
    assert!(step
        .rejected
        .is_some_and(|w| w.contains("Retried once, refused again")));
    assert_eq!(llm.calls().len(), 2);
}

// VC: a reply that is only Removed lines, with a reason for every old rule, means no rules remain,
// even without the NO RULES line. One old rule left unexplained is still refused.
#[test]
fn removed_lines_explain_every_old_rule() {
    let rules = vec![
        "Keep emails short".to_string(),
        "Sign off with Cheers".to_string(),
    ];
    let batch = vec![comment(1, "Hi", "no rules at all, just tidy it")];
    let reply = "Removed: Keep emails short | no rules at all\n\
                 - Removed: Sign off with Cheers | no rules at all";
    let step = fold(&ScriptedLlm::new(&[reply]), &rules, &batch).unwrap();
    assert_eq!(step.rejected, None);
    assert!(step.rules.is_empty(), "{:?}", step.rules);
    assert_eq!(step.removed.len(), 2, "{:?}", step.removed);

    let partial = "Removed: Keep emails short | no rules at all";
    let llm = ScriptedLlm::new(&[partial]);
    let step = fold(&llm, &rules, &batch).unwrap();
    assert_eq!(step.rules, rules);
    assert!(step
        .rejected
        .is_some_and(|w| w.contains("the reply had no rules")));

    // A Removed line with no reason explains nothing.
    let no_reason = "Removed: Keep emails short\nRemoved: Sign off with Cheers";
    let step = fold(&ScriptedLlm::new(&[no_reason]), &rules, &batch).unwrap();
    assert_eq!(step.rules, rules);
    assert!(step.rejected.is_some());
}

// Planner #33: a removal stands only on a general comment (a whole-word cue such as "stop",
// "never" or "from now on"). A comment about one case means narrow the rule: the reply is refused
// and re-asked once. It covers Removed lines, Removed-only replies (VC's all-removed path, even on
// a one-rule sheet) and rules reversed with a negation.
#[test]
fn removal_needs_a_general_comment() {
    let rules = vec!["Keep emails short".to_string()];
    let scoped = vec![
        comment(
            1,
            "Dear Dean Patel, thanks. Best, Ana",
            "this one to the dean should be longer and more formal",
        ),
        comment(
            2,
            "Dear Ms Kim. Ana",
            "emails to senior staff need more detail",
        ),
    ];
    // The real model's run-2 reply: refused, then the retry narrows.
    let bad = "- Keep emails detailed, except for very quick, informal messages\n\
               Removed: Keep emails short | this one to the dean should be longer and more formal";
    let narrowed = "- Keep emails short, except formal emails to senior staff";
    let llm = ScriptedLlm::new(&[bad, narrowed]);
    let step = fold(&llm, &rules, &scoped).unwrap();
    assert_eq!(step.rejected, None);
    assert_eq!(step.rules, vec![narrowed[2..].to_string()]);
    let calls = llm.calls();
    assert_eq!(calls.len(), 2, "one retry");
    assert!(
        calls[1].0.suffix.contains("narrow it with an exception"),
        "{}",
        calls[1].0.suffix
    );

    // Refused both times: the rules are kept.
    let refused = [
        bad,
        // VC: a Removed-only reply on a one-rule sheet goes through the all-removed path.
        "Removed: Keep emails short | emails to senior staff need more detail",
        // A negated rule is a removal too.
        "- Do not keep emails short",
        // A reason that quotes no comment cites nothing general.
        "- Write more\nRemoved: Keep emails short | the user seems to like detail",
    ];
    for reply in refused {
        let step = fold(&ScriptedLlm::new(&[reply]), &rules, &scoped).unwrap();
        assert_eq!(step.rules, rules, "{reply:?}");
        let why = step
            .rejected
            .unwrap_or_else(|| panic!("{reply:?} was accepted"));
        assert!(why.contains("citing a comment about one case"), "{why}");
    }

    // General comments: each cue, whole words, any case. The planner's own example first.
    for said in [
        "I prefer detailed emails from now on",
        "Stop making them short",
        "never cut them down",
        "don't keep them short",
        "don\u{2019}t keep them short",
        "Do Not keep them short",
        "no longer short, please",
        "always write more",
        "every email needs detail",
        "make all of them longer",
        "not short anymore",
        "write in detail instead",
        "going forward, write more",
        "in general, more detail",
    ] {
        let batch = vec![comment(1, "Hi", said)];
        let reply = format!("- Write in detail\nRemoved: Keep emails short | {said}");
        let step = fold(&ScriptedLlm::new(&[reply.as_str()]), &rules, &batch).unwrap();
        assert_eq!(step.rejected, None, "{said:?} is general");
        assert_eq!(step.removed.len(), 1, "{said:?}");
        // The negation path stands on it too.
        let step = fold(
            &ScriptedLlm::new(&["- Do not keep emails short"]),
            &rules,
            &batch,
        )
        .unwrap();
        assert_eq!(step.rejected, None, "{said:?}: negated rule");
    }

    // Whole words only: "stopping", "everyone" and "allow" are not cues.
    for said in [
        "stopping by later, this one should be longer",
        "everyone at the dean's office reads this one, make it longer",
        "allow this one to be longer",
    ] {
        let batch = vec![comment(1, "Hi", said)];
        let reply = format!("- Write in detail\nRemoved: Keep emails short | {said}");
        let step = fold(&ScriptedLlm::new(&[reply.as_str()]), &rules, &batch).unwrap();
        assert!(step.rejected.is_some(), "{said:?} is about one case");
    }
}

// VC L-M1: a Removed line written as a list item
// VC L-L4: rules compare as whole words, so "Be short" is not kept by "Be shorter than usual".
#[test]
fn removed_list_item_and_whole_word_rules() {
    let rules = vec!["Keep emails short".to_string(), "Be brief".to_string()];
    // A general comment (planner #33), so the removals below stand on it.
    let batch = vec![comment(1, "Hi", "always full detail please")];
    let reply = "- Be brief\n- Removed: Keep emails short | always full detail please";
    let step = fold(&ScriptedLlm::new(&[reply]), &rules, &batch).unwrap();
    assert_eq!(step.rejected, None);
    assert_eq!(step.rules, vec!["Be brief".to_string()]);
    assert_eq!(
        step.removed,
        vec![(
            "Keep emails short".to_string(),
            "always full detail please".to_string()
        )]
    );

    let rules = vec!["Be brief".to_string()];
    let step = fold(
        &ScriptedLlm::new(&["- Be briefer than usual"]),
        &rules,
        &batch,
    )
    .unwrap();
    let why = step
        .rejected
        .expect("\"Be briefer\" is not \"Be brief\" kept");
    assert!(why.contains("without naming"), "{why}");

    // VC L-L5: a "Removed:" item with no reason is never a rule, and the removal is still unexplained.
    let step = fold(&ScriptedLlm::new(&["- Removed: Be brief"]), &rules, &batch).unwrap();
    assert!(step
        .rejected
        .is_some_and(|w| w.contains("no rules") || w.contains("without naming")));
    // Seen on the real model: the reason after "because" or a dash counts.
    for reply in [
        "Removed: Be brief because always full detail please",
        "Removed: Be brief \u{2014} always full detail please",
    ] {
        let step = fold(&ScriptedLlm::new(&[reply, ""]), &rules, &batch).unwrap();
        let with_none = format!("NO RULES\n{reply}");
        let ok = fold(&ScriptedLlm::new(&[with_none.as_str()]), &rules, &batch).unwrap();
        assert_eq!(ok.rejected, None, "{reply:?}");
        assert_eq!(ok.removed.len(), 1, "{reply:?}");
        // VC's guard (supersedes the old "needs NO RULES" assert): a Removed line with a reason for
        // every old rule means none remain, NO RULES or not.
        assert_eq!(step.rejected, None, "{reply:?}");
        assert!(step.rules.is_empty(), "{reply:?}");
        assert_eq!(step.removed.len(), 1, "{reply:?}");
    }
}

// Decision 31: a Removed line for a rule that is still there, narrowed, is a narrowing; and the
// model's capitals are kept.
#[test]
fn narrowed_rule_is_not_logged_as_removed() {
    let rules = vec!["Sign off with Cheers".to_string()];
    let batch = vec![comment(1, "Dear Dean", "formal ones need Best regards")];
    let reply = "- Sign off with Cheers, except formal emails\nRemoved: Sign off with Cheers | formal ones need Best regards";
    let step = fold(&ScriptedLlm::new(&[reply]), &rules, &batch).unwrap();
    assert_eq!(step.rejected, None);
    assert_eq!(
        step.rules,
        vec!["Sign off with Cheers, except formal emails".to_string()]
    );
    assert!(step.removed.is_empty(), "{:?}", step.removed);
    assert_eq!(step.narrowed, vec!["Sign off with Cheers".to_string()]);

    let dir = logs();
    let store = FakeStore::with("email", "- Sign off with Cheers\n", batch);
    condense_week(
        &store,
        &FixedClock(now()),
        &ScriptedLlm::new(&[reply]),
        "email",
        CTX,
        &dir,
    )
    .unwrap();
    assert_eq!(
        store.sheet("email"),
        "- Sign off with Cheers, except formal emails\n"
    );
    let log = std::fs::read_to_string(dir.join("email-2026-W48.md")).unwrap();
    assert!(
        log.contains("Narrowed \"Sign off with Cheers\"") && !log.contains("Removed \""),
        "{log}"
    );
}

// Decision 26: every step's before and after is logged for the user.
#[test]
fn fold_log_kept() {
    let dir = logs();
    let store = FakeStore::with(
        "chill message",
        "- Be casual\n",
        vec![comment(1, "yo", "no emojis please")],
    );
    let llm = ScriptedLlm::new(&["- Be casual\n- No emojis"]);
    condense_week(&store, &FixedClock(now()), &llm, "chill message", CTX, &dir).unwrap();

    let log = std::fs::read_to_string(dir.join("chill message-2026-W48.md")).expect("the log file");
    assert!(log.contains("Step 1"), "{log}");
    assert!(log.contains("Before:\n- Be casual"), "{log}");
    assert!(log.contains("After:\n- Be casual\n- No emojis"), "{log}");

    // A rejected step is logged too, with its reason.
    let store = FakeStore::with(
        "chill message",
        "- Be casual\n",
        vec![comment(1, "yo", "hmm")],
    );
    condense_week(
        &store,
        &FixedClock(now()),
        &ScriptedLlm::new(&["nonsense"]),
        "chill message",
        CTX,
        &dir,
    )
    .unwrap();
    let log = std::fs::read_to_string(dir.join("chill message-2026-W48.md")).unwrap();
    assert!(
        log.contains("Rejected, rules kept: the reply had no rules"),
        "{log}"
    );
}

#[test]
fn condense_cleans_reply() {
    let store = FakeStore::with(
        "notes",
        "",
        vec![comment(1, "meeting notes", "use headings")],
    );
    let llm = ScriptedLlm::new(&[
        "Here is the revised rulesheet:\n\n```markdown\n- Use headings for each topic\n  - Keep bullets terse\n```\nLet me know!",
    ]);

    let out = condense_week(&store, &FixedClock(now()), &llm, "notes", CTX, &logs()).unwrap();

    let sheet = "- Use headings for each topic\n- Keep bullets terse\n";
    assert_eq!(
        out,
        RuleChange::Updated {
            rulesheet: sheet.into()
        }
    );
    assert_eq!(store.sheet("notes"), sheet);
}

#[test]
fn condense_same_sheet_is_unchanged() {
    let store = FakeStore::with(
        "email",
        "- Keep emails short\n",
        vec![comment(1, "Hi", "good")],
    );
    let llm = ScriptedLlm::new(&["- Keep emails short"]);

    let out = condense_week(&store, &FixedClock(now()), &llm, "email", CTX, &logs()).unwrap();

    assert_eq!(out, RuleChange::Unchanged);
    assert_eq!(store.set_calls(), 0);
}

// ---------- mode_from_context ----------

fn known() -> Vec<String> {
    ["email", "chill message", "ai prompt", "notes"]
        .iter()
        .map(|s| s.to_string())
        .collect()
}

#[test]
fn mode_from_context_maps_known() {
    let llm = ScriptedLlm::new(&["Email."]);
    let mode = mode_from_context(&llm, "I need an email for the landlord", &known()).unwrap();
    assert_eq!(mode, "email");
    let calls = llm.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].1, Priority::Dictation);
    let sent = text_of(&calls[0].0);
    assert!(sent.contains("I need an email for the landlord"));
    for k in known() {
        assert!(sent.contains(&k), "known mode {k} missing from the prompt");
    }
}

#[test]
fn mode_from_context_returns_the_known_spelling() {
    let known = vec!["Chill Message".to_string()];
    let llm = ScriptedLlm::new(&["\"chill message\"\n"]);
    assert_eq!(
        mode_from_context(&llm, "texting my friend", &known).unwrap(),
        "Chill Message"
    );
}

#[test]
fn names_new_mode() {
    let llm = ScriptedLlm::new(&["cover letter"]);
    let mode = mode_from_context(&llm, "I am drafting a cover letter", &known()).unwrap();
    assert_eq!(mode, "cover letter");
}

#[test]
fn rambling_reply_maps_to_a_known_mode_or_fails() {
    // A sentence that names a known mode means that mode.
    let llm =
        ScriptedLlm::new(&["I think the best mode for this would be a formal email to a manager"]);
    assert_eq!(
        mode_from_context(&llm, "I need an email for the landlord", &known()).unwrap(),
        "email"
    );
    // A sentence that names none is not a mode name.
    let llm = ScriptedLlm::new(&["I am not sure what to call this kind of writing"]);
    assert!(mode_from_context(&llm, "anything", &known()).is_err());

    let llm = ScriptedLlm::new(&["   \n"]);
    assert!(mode_from_context(&llm, "anything", &known()).is_err());
}

// t6-vf-13: answers that used to become junk modes.
#[test]
fn junk_answers_are_not_new_modes() {
    for answer in ["The mode is email.", "emails", "Email mode"] {
        let llm = ScriptedLlm::new(&[answer]);
        assert_eq!(
            mode_from_context(&llm, "a note to the dean", &known()).unwrap(),
            "email",
            "{answer:?}"
        );
    }
    for answer in ["the mode is", "this one", "a"] {
        let llm = ScriptedLlm::new(&[answer]);
        assert!(
            mode_from_context(&llm, "something", &known()).is_err(),
            "{answer:?}"
        );
    }
}

// ---------- the user's own rulesheet ----------

// t6-vf-09: lines the user wrote that aren't "- " rules are never deleted.
#[test]
fn keeps_the_users_own_lines() {
    let sheet =
        "# Email rules\nI write to my team a lot.\n* Keep emails short\n1. Use first names\n";
    let store = FakeStore::with(
        "email",
        sheet,
        vec![comment(1, "Hi Bo", "sign off with Cheers")],
    );
    let llm = ScriptedLlm::new(&["- Keep emails short\n- Use first names\n- Sign off with Cheers"]);

    let out = condense_week(&store, &FixedClock(now()), &llm, "email", CTX, &logs()).unwrap();

    let want = "# Email rules\nI write to my team a lot.\n\n- Keep emails short\n- Use first names\n- Sign off with Cheers\n";
    assert_eq!(
        out,
        RuleChange::Updated {
            rulesheet: want.into()
        }
    );
    let sent = text_of(&llm.calls()[0].0);
    assert!(
        sent.contains("- Keep emails short") && sent.contains("- Use first names"),
        "every list style is a rule"
    );
}

// t6-vf-10: the last rule can go when the comments reverse it.
#[test]
fn removes_the_last_rule() {
    let store = FakeStore::with(
        "email",
        "- Keep emails short\n",
        vec![comment(1, "Hi", "stop making them short")],
    );
    let llm = ScriptedLlm::new(&["NO RULES\nRemoved: Keep emails short | stop making them short"]);

    let out = condense_week(&store, &FixedClock(now()), &llm, "email", CTX, &logs()).unwrap();

    assert_eq!(
        out,
        RuleChange::Updated {
            rulesheet: String::new()
        }
    );
    assert_eq!(store.sheet("email"), "");
}

// t6-vf-08: a sheet too long to come back whole within the reply cap is left alone, not cut.
#[test]
fn refuses_a_sheet_too_long_to_revise() {
    let sheet: String = (0..400)
        .map(|n| format!("- Rule {n:03}: keep it brief and plain always\n"))
        .collect();
    let store = FakeStore::with("email", &sheet, vec![comment(1, "Hi", "too blunt")]);
    let llm = ScriptedLlm::new(&["- one rule"]);

    let err = condense_week(&store, &FixedClock(now()), &llm, "email", 8192, &logs())
        .unwrap_err()
        .to_string();

    assert!(err.contains("too long"), "{err}");
    assert_eq!(llm.calls().len(), 0);
    assert_eq!(store.sheet("email"), sheet);
}
