//! The user's private word list ("Words", t10 W1, decision 56) in `whisper.db`: spellings, their
//! heard forms, where each came from, use counts and the 90-day fade. It never leaves the data
//! folder; nothing here logs a word, and no error quotes one.

use super::db::{ts, Db};
use crate::ipc::settings::{WordKind, WordRow, WordSource, WordState};
use chrono::{DateTime, Utc};
use rusqlite::{params, OptionalExtension, Transaction};
use whisper_ai::words;
use whisper_ai::words::replace::Entry;

/// What one correction taught (`Db::word_learn`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Learned {
    /// Something waits for Keep: a new suggested word, or a new heard form (pending), also on an
    /// active word.
    Suggested(i64),
    /// A second identical correction made the heard form live, and its word active, on its own.
    Activated(i64),
    /// One more correction of a heard form already live.
    Known(i64),
    /// Nothing learned: a common word, an edit of case only, a removed word (the user's Undo), or a
    /// heard form another word owns.
    Refused,
}

/// Set once the old custom-words setting has been imported (`settings` table).
const IMPORTED_KEY: &str = "words.custom_words_imported";

fn kind_str(k: WordKind) -> &'static str {
    match k {
        WordKind::Hotword => "hotword",
        WordKind::Replacement => "replacement",
        WordKind::Both => "both",
    }
}

fn kind_from(s: &str) -> WordKind {
    match s {
        "hotword" => WordKind::Hotword,
        "replacement" => WordKind::Replacement,
        _ => WordKind::Both,
    }
}

fn source_str(s: WordSource) -> &'static str {
    match s {
        WordSource::Manual => "manual",
        WordSource::Draft => "draft",
        WordSource::AfterPaste => "after_paste",
        WordSource::Import => "import",
    }
}

fn source_from(s: &str) -> WordSource {
    match s {
        "draft" => WordSource::Draft,
        "after_paste" => WordSource::AfterPaste,
        "import" => WordSource::Import,
        _ => WordSource::Manual,
    }
}

fn state_str(s: WordState) -> &'static str {
    match s {
        WordState::Suggested => "suggested",
        WordState::Active => "active",
        WordState::Removed => "removed",
    }
}

fn state_from(s: &str) -> WordState {
    match s {
        "active" => WordState::Active,
        "removed" => WordState::Removed,
        _ => WordState::Suggested,
    }
}

fn tidy(text: &str) -> anyhow::Result<String> {
    words::tidy(text).map_err(|why| anyhow::anyhow!(why))
}

fn same(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

/// The heard forms to store for `text`: tidied, without the spelling itself, each once.
fn tidy_heard(text: &str, heard: &[String]) -> anyhow::Result<Vec<String>> {
    let mut out: Vec<String> = Vec::new();
    for h in heard {
        let h = tidy(h)?;
        if !same(&h, text) && !out.iter().any(|o| same(o, &h)) {
            out.push(h);
        }
    }
    Ok(out)
}

// The two lookups compare in Rust (`same`, Unicode lower case): SQLite's NOCASE folds only A-Z, so
// "Émile" and "émile" would be two words, and two words owning "zoé" and "zoÉ" would each block
// the other from replacing anything (VC's vc-hunt-L25).
fn entry_by_text(tx: &Transaction, text: &str) -> rusqlite::Result<Option<(i64, WordState)>> {
    let mut st = tx.prepare("SELECT id, state, text FROM lexicon")?;
    let rows = st
        .query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let found = rows.into_iter().find(|(_, _, t)| same(t, text));
    Ok(found.map(|(id, state, _)| (id, state_from(&state))))
}

fn owner_of(tx: &Transaction, heard: &str) -> rusqlite::Result<Option<i64>> {
    let mut st = tx.prepare("SELECT entry, heard FROM lexicon_heard")?;
    let rows = st
        .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let found = rows.into_iter().find(|(_, h)| same(h, heard));
    Ok(found.map(|(entry, _)| entry))
}

/// Whether a heard form has punctuation at the edge of a word, or a word ending in "'s". The
/// transcript's words are compared without them, so it would never match, and dropping them could
/// turn "C++" into "C" (VC's vc-hunt-L24). Punctuation inside a word ("sherpa-onnx") is fine.
fn edge_punctuation(heard: &str) -> bool {
    heard.split_whitespace().any(|w| {
        let core = w.trim_matches(|c: char| !c.is_alphanumeric());
        let k = core.to_lowercase().replace('\u{2019}', "'");
        core.len() != w.len() || (k.len() > 2 && k.ends_with("'s"))
    })
}

/// Set once the d225 pass over the learned heard forms has run (`settings` table). Its own key
/// (d229): a database where a build with decision 168's first check set `D168_CHECKED_KEY` still
/// gets this pass.
const D225_CHECKED_KEY: &str = "words.d225_checked";

/// What decision 168's first check set in builds before d229. Nothing reads it now; tests set it
/// to stand for such a database.
#[cfg(test)]
const D168_CHECKED_KEY: &str = "words.d168_checked";

/// Reads a word's heard forms, and which of them are still pending or switched off.
fn fill_heard(conn: &rusqlite::Connection, row: &mut WordRow) -> rusqlite::Result<()> {
    let mut st = conn.prepare(
        "SELECT heard, pending, off FROM lexicon_heard WHERE entry = ?1
         ORDER BY id",
    )?;
    let all = st
        .query_map([row.id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, bool>(1)?,
                r.get::<_, bool>(2)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    row.pending = all
        .iter()
        .filter(|(_, p, _)| *p)
        .map(|(h, _, _)| h.clone())
        .collect();
    row.off = all
        .iter()
        .filter(|(_, _, o)| *o)
        .map(|(h, _, _)| h.clone())
        .collect();
    row.heard = all.into_iter().map(|(h, _, _)| h).collect();
    Ok(())
}

/// Replaces an entry's heard forms with `heard`, keeping the correction counts and the pending
/// state of those it keeps (VB t10-3 M3: the Words screen sends `row.heard` back when it pins or
/// renames, which must not make a pending slip live); forms new to the list are live. Only forms
/// in `read`, the list the caller last read, are taken out (vc-hunt-M18: one learned since stays);
/// `None` takes out every form not in `heard`. Fails, changing nothing, when another word owns one
/// of them.
fn set_heard(
    tx: &Transaction,
    id: i64,
    heard: &[String],
    read: Option<&[String]>,
    now: &str,
) -> anyhow::Result<()> {
    for h in heard {
        if owner_of(tx, h)?.is_some_and(|o| o != id) {
            anyhow::bail!("one of those heard forms already belongs to another word");
        }
    }
    let mut st = tx.prepare("SELECT heard FROM lexicon_heard WHERE entry = ?1")?;
    let kept = st
        .query_map([id], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    drop(st);
    let named = |list: &[String], o: &String| list.iter().any(|h| same(h, o));
    // VC's vc-hunt-L24: a new form with punctuation at a word's edge is refused; one stored
    // before the rule stays, so a Pin still works.
    if heard
        .iter()
        .any(|h| !named(kept.as_slice(), h) && edge_punctuation(h))
    {
        anyhow::bail!(
            "a heard form can't have punctuation at the start or end of a word, or end in 's"
        );
    }
    let gone = |o: &&String| !named(heard, o) && read.is_none_or(|r| named(r, o));
    // d279: a form the user took out is a delete.
    if kept.iter().any(|o| gone(&o)) {
        crate::store::migrations::drop_backup_of(tx)?;
    }
    for old in kept.iter().filter(gone) {
        tx.execute(
            "DELETE FROM lexicon_heard WHERE entry = ?1 AND heard = ?2",
            params![id, old],
        )?;
    }
    for h in heard {
        match kept.iter().find(|o| same(o, h)) {
            // A case-only change of a form the word has renames it, never a twin (vc-hunt-L25).
            Some(old) if old != h => {
                tx.execute(
                    "UPDATE lexicon_heard SET heard = ?3 WHERE entry = ?1 AND heard = ?2",
                    params![id, old, h],
                )?;
            }
            // d221: a form new to the list is typed by the user, so it is the user's.
            _ => {
                tx.execute(
                    "INSERT INTO lexicon_heard (entry, heard, corrections, created, live_by)
                     VALUES (?1, ?2, 0, ?3, 'user')
                     ON CONFLICT (heard) DO UPDATE SET heard = excluded.heard",
                    params![id, h, now],
                )?;
            }
        }
    }
    Ok(())
}

/// Every word on `conn`, as `Db::words` gives them. Its statements end before it returns, so
/// none stays open on the connection (d197 (b)).
fn words_on(conn: &rusqlite::Connection) -> rusqlite::Result<Vec<WordRow>> {
    let mut st = conn.prepare(
        "SELECT id, text, kind, source, state, pinned, hits, created, last_used FROM lexicon
         ORDER BY text COLLATE NOCASE, id",
    )?;
    let mut rows = st
        .query_map([], |r| {
            Ok(WordRow {
                id: r.get(0)?,
                text: r.get(1)?,
                heard: Vec::new(),
                pending: Vec::new(),
                off: Vec::new(),
                kind: kind_from(&r.get::<_, String>(2)?),
                source: source_from(&r.get::<_, String>(3)?),
                state: state_from(&r.get::<_, String>(4)?),
                pinned: r.get(5)?,
                hits: r.get(6)?,
                created: r.get(7)?,
                last_used: r.get(8)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for row in &mut rows {
        fill_heard(conn, row)?;
    }
    Ok(rows)
}

/// Whether a rule's spelling is ordinary words and not a name (d222): no word has a capital
/// letter, and every word is English, or every word is English or a number and so is the heard
/// form (a number pair, d228: "15" -> "16"; vb-d228-L1: "twenny" -> "20" is learnable today and
/// stays live). The list keeps no sentence context, so a capital always means a name (Grace,
/// Mark): the choice that leaves working corrections alone.
fn plain_spelling(heard: &str, text: &str) -> bool {
    let number_pair = || words::all_english_or_number(text) && words::all_english_or_number(heard);
    !text.chars().any(char::is_uppercase) && (words::all_english(text) || number_pair())
}

/// Whether a rule turns one name into another (d228): both sides are real words (first names
/// count) and the heard form has a name in it. Today's rule refuses these ("Ian" -> "Amy"); a
/// name learned from English sounds ("grays" -> "Grace", d222) or from a heard form that isn't a
/// real word ("Orivne" -> "Oriven") is not one.
fn name_for_name(heard: &str, text: &str) -> bool {
    words::all_real(heard) && !words::all_english_or_number(heard) && words::all_real(text)
}

impl Db {
    /// Every word, removed ones too (the Words screen's "Never learn this" list), by spelling
    /// (case-insensitively), each with its heard forms.
    pub fn words(&self) -> anyhow::Result<Vec<WordRow>> {
        Ok(words_on(&self.conn())?)
    }

    /// d197 (b): the same list on the read connection, so the Words screen's read never waits
    /// for a write.
    pub fn words_read(&self) -> anyhow::Result<Vec<WordRow>> {
        self.with_reader(words_on)
    }

    /// One word by id, removed or not.
    pub fn word(&self, id: i64) -> anyhow::Result<Option<WordRow>> {
        let row = {
            let conn = self.conn();
            conn.query_row(
                "SELECT id, text, kind, source, state, pinned, hits, created, last_used
                 FROM lexicon WHERE id = ?1",
                [id],
                |r| {
                    Ok(WordRow {
                        id: r.get(0)?,
                        text: r.get(1)?,
                        heard: Vec::new(),
                        pending: Vec::new(),
                        off: Vec::new(),
                        kind: kind_from(&r.get::<_, String>(2)?),
                        source: source_from(&r.get::<_, String>(3)?),
                        state: state_from(&r.get::<_, String>(4)?),
                        pinned: r.get(5)?,
                        hits: r.get(6)?,
                        created: r.get(7)?,
                        last_used: r.get(8)?,
                    })
                },
            )
            .optional()?
        };
        let Some(mut row) = row else { return Ok(None) };
        fill_heard(&self.conn(), &mut row)?;
        Ok(Some(row))
    }

    /// Adds a word the user typed, active at once. A removed word with that spelling comes back;
    /// one already in the list is refused. Returns its id.
    pub fn word_add(
        &self,
        text: &str,
        heard: &[String],
        now: DateTime<Utc>,
    ) -> anyhow::Result<i64> {
        let text = tidy(text)?;
        let heard = tidy_heard(&text, heard)?;
        let now = ts(&now);
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let id = match entry_by_text(&tx, &text)? {
            Some((id, WordState::Removed)) => {
                tx.execute(
                    "UPDATE lexicon SET text = ?2, source = 'manual', state = 'active',
                     last_used = ?3 WHERE id = ?1",
                    params![id, text, now],
                )?;
                id
            }
            Some(_) => anyhow::bail!("that word is already in your list"),
            None => {
                tx.execute(
                    "INSERT INTO lexicon (text, source, state, created) VALUES (?1, 'manual', 'active', ?2)",
                    params![text, now],
                )?;
                tx.last_insert_rowid()
            }
        };
        set_heard(&tx, id, &heard, None, &now)?;
        tx.commit()?;
        Ok(id)
    }

    /// Changes a word's spelling, heard forms (the whole list) and pin.
    pub fn word_update(
        &self,
        id: i64,
        text: &str,
        heard: &[String],
        pinned: bool,
        now: DateTime<Utc>,
    ) -> anyhow::Result<()> {
        self.word_edit(id, text, heard, None, pinned, now)
    }

    /// As `word_update`, but only heard forms in `read`, the list the caller last read, can be
    /// taken out (vc-hunt-M18): a form learned since the Words page loaded stays when it pins or
    /// edits. `None` takes out every form not in `heard`.
    pub fn word_edit(
        &self,
        id: i64,
        text: &str,
        heard: &[String],
        read: Option<&[String]>,
        pinned: bool,
        now: DateTime<Utc>,
    ) -> anyhow::Result<()> {
        let text = tidy(text)?;
        let heard = tidy_heard(&text, heard)?;
        let now = ts(&now);
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        match entry_by_text(&tx, &text)? {
            Some((other, _)) if other != id => {
                anyhow::bail!("another word already has that spelling")
            }
            _ => {}
        }
        let changed = tx.execute(
            "UPDATE lexicon SET text = ?2, pinned = ?3 WHERE id = ?1",
            params![id, text, pinned],
        )?;
        anyhow::ensure!(changed == 1, "that word is no longer in your list");
        set_heard(&tx, id, &heard, read, &now)?;
        tx.commit()?;
        Ok(())
    }

    /// Keep (active), back to suggested, or Undo (removed: never learned again on its own). A word
    /// made active counts as used now, so it doesn't fade at once.
    pub fn word_set_state(
        &self,
        id: i64,
        state: WordState,
        now: DateTime<Utc>,
    ) -> anyhow::Result<()> {
        let conn = self.conn();
        let changed = conn.execute(
            "UPDATE lexicon SET state = ?2,
             last_used = CASE WHEN ?2 = 'active' THEN ?3 ELSE last_used END WHERE id = ?1",
            params![id, state_str(state), ts(&now)],
        )?;
        anyhow::ensure!(changed == 1, "that word is no longer in your list");
        Ok(())
    }

    /// Deletes a word and its heard forms for good (the user's delete on the Words screen).
    pub fn word_delete(&self, id: i64) -> anyhow::Result<()> {
        let conn = self.conn();
        crate::store::migrations::drop_backup_of(&conn)?;
        conn.execute("DELETE FROM lexicon WHERE id = ?1", [id])?;
        Ok(())
    }

    /// Learns from one correction of `heard` to `text` (W5's draft edits, W6's edits after pasting).
    /// One correction suggests the word; a second identical one makes it active on its own (decision
    /// 56). Common words, ordinary English words on either side (vb-hunt-w-H1), two real words
    /// (decision 168; numbers and first names are real, d228), edits of case only, removed words
    /// and heard forms another word owns are refused. A one-word heard form that is a common word
    /// is never stored: it would replace that word everywhere.
    pub fn word_learn(
        &self,
        heard: &str,
        text: &str,
        source: WordSource,
        now: DateTime<Utc>,
    ) -> anyhow::Result<Learned> {
        let (Ok(heard), Ok(text)) = (tidy(heard), tidy(text)) else {
            return Ok(Learned::Refused);
        };
        // Never from a common word, nor an edit that is a different word rather than a mishearing
        // ("Sam" -> "Jo"; CoS ruling on VB t10-3 W5-M1). Nor between ordinary English words on
        // either side ("fifteen" -> "fifty", vb-hunt-w-H1): they sound alike, but one is not a
        // mishearing of the other, and learning it would rewrite every later "fifteen". Nor one
        // from a real word to another (decision 168; numbers and first names are real, d228:
        // "Jon" and "John" can be different people; the user can still add one by hand).
        if same(&heard, &text)
            || words::all_common(&text)
            || words::all_common(&heard)
            || words::all_english(&text)
            || words::all_english(&heard)
            || (words::all_real(&heard) && words::all_real(&text))
            || !words::close(&heard, &text)
        {
            return Ok(Learned::Refused);
        }
        let now = ts(&now);
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        // Never from a word that is itself a spelling in the list (CoS ruling on VB t10-3 W5-M1):
        // "Erin" fixed to "Oriven" when both are the user's names is a content change.
        if entry_by_text(&tx, &heard)?.is_some() {
            return Ok(Learned::Refused);
        }
        let owner = owner_of(&tx, &heard)?;
        let learned = match entry_by_text(&tx, &text)? {
            Some((_, WordState::Removed)) => Learned::Refused,
            Some((id, _)) if owner.is_some_and(|o| o != id) => Learned::Refused,
            Some((id, state)) => {
                // A new heard form waits (pending), even on an active word (VB t10-3 M2): one slip
                // ("Erin" fixed to "Oriven" once) must not start replacing a real name.
                tx.execute(
                    "INSERT INTO lexicon_heard (entry, heard, corrections, pending, created)
                     VALUES (?1, ?2, 1, 1, ?3)
                     ON CONFLICT (heard) DO UPDATE SET corrections = corrections + 1",
                    params![id, heard, now],
                )?;
                let (corrections, pending): (i64, bool) = tx.query_row(
                    "SELECT corrections, pending FROM lexicon_heard WHERE heard = ?1",
                    [&heard],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )?;
                if !pending && state != WordState::Suggested {
                    Learned::Known(id)
                } else if !pending || corrections >= 2 {
                    // A second identical fix, or a fix through a live heard form of a word that
                    // faded back to suggested (VB t10-3 L9): the word is active again.
                    // d221: a form this fix makes live is Whisper's; one already live keeps who
                    // made it so.
                    tx.execute(
                        "UPDATE lexicon_heard SET live_by = CASE WHEN pending = 1 THEN 'whisper'
                         ELSE live_by END, pending = 0 WHERE heard = ?1",
                        [&heard],
                    )?;
                    tx.execute(
                        "UPDATE lexicon SET state = 'active', last_used = ?2 WHERE id = ?1",
                        params![id, now],
                    )?;
                    Learned::Activated(id)
                } else {
                    Learned::Suggested(id)
                }
            }
            None if owner.is_some() => Learned::Refused,
            None => {
                tx.execute(
                    "INSERT INTO lexicon (text, source, state, created) VALUES (?1, ?2, 'suggested', ?3)",
                    params![text, source_str(source), now],
                )?;
                let id = tx.last_insert_rowid();
                tx.execute(
                    "INSERT INTO lexicon_heard (entry, heard, corrections, pending, created)
                     VALUES (?1, ?2, 1, 1, ?3)",
                    params![id, heard, now],
                )?;
                Learned::Suggested(id)
            }
        };
        tx.commit()?;
        Ok(learned)
    }

    /// Keep, on a "Learned" notice or the Words page: that heard form goes live, and its word is
    /// active. An empty `heard` keeps the word alone. A removed word is refused (vc-hunt-M18: a
    /// page or card read before its "Never learn" can still offer Keep).
    pub fn word_keep(&self, id: i64, heard: &str, now: DateTime<Utc>) -> anyhow::Result<()> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let state: Option<String> = tx
            .query_row("SELECT state FROM lexicon WHERE id = ?1", [id], |r| {
                r.get(0)
            })
            .optional()?;
        match state.as_deref().map(state_from) {
            None => anyhow::bail!("that word is no longer in your list"),
            Some(WordState::Removed) => anyhow::bail!("that word was removed; add it again first"),
            Some(_) => {}
        }
        tx.execute(
            "UPDATE lexicon SET state = 'active', last_used = ?2 WHERE id = ?1",
            params![id, ts(&now)],
        )?;
        tx.execute(
            "UPDATE lexicon_heard SET pending = 0, live_by = 'user'
             WHERE entry = ?1 AND heard = ?2",
            params![id, heard.trim()],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Keep all, on the Words screen (t10-5, the CoS's ruling on VB L2): in one go, the word is
    /// active and every pending heard form of it is live. Only on the user's tap; a removed word is
    /// refused (the user said never), as is one no longer in the list.
    pub fn word_keep_all(&self, id: i64, now: DateTime<Utc>) -> anyhow::Result<()> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let state: Option<String> = tx
            .query_row("SELECT state FROM lexicon WHERE id = ?1", [id], |r| {
                r.get(0)
            })
            .optional()?;
        match state.as_deref().map(state_from) {
            None => anyhow::bail!("that word is no longer in your list"),
            Some(WordState::Removed) => anyhow::bail!("that word was removed; add it again first"),
            // Keep all is for a suggested word (VC t10-5 L2): an active word's waiting forms are
            // kept one by one (`word_keep`).
            Some(WordState::Active) => {
                anyhow::bail!("that word is already kept; keep its waiting forms one by one")
            }
            Some(WordState::Suggested) => {}
        }
        tx.execute(
            "UPDATE lexicon SET state = 'active', last_used = ?2 WHERE id = ?1",
            params![id, ts(&now)],
        )?;
        tx.execute(
            "UPDATE lexicon_heard SET pending = 0, live_by = 'user' WHERE entry = ?1",
            [id],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Drops one pending heard form (the "×" on a pending chip; the CoS, t10-5): the word, its state
    /// and its live forms are left as they are. A form that is live, or not this word's, is refused
    /// and nothing changes.
    pub fn word_drop_pending(&self, id: i64, heard: &str) -> anyhow::Result<()> {
        let conn = self.conn();
        // d279: the user drops a heard form, so the pre-update copy goes first.
        crate::store::migrations::drop_backup_of(&conn)?;
        let dropped = conn.execute(
            "DELETE FROM lexicon_heard WHERE entry = ?1 AND heard = ?2 AND pending = 1",
            params![id, heard.trim()],
        )?;
        anyhow::ensure!(dropped == 1, "that heard form isn't waiting for Keep");
        Ok(())
    }

    /// Undo, on a "Learned" notice: only that heard form goes; a word already active stays (CoS
    /// ruling on VB t10-3 M2), and so does a suggested one with other live heard forms (VB's w-M2:
    /// one faded back, or seeded and kept). A word that was only suggested is removed instead
    /// (never learned again on its own), keeping its heard form so the same correction isn't
    /// learned again.
    pub fn word_undo(&self, id: i64, heard: &str) -> anyhow::Result<()> {
        let mut conn = self.conn();
        // d279: the user takes a learned form back, so the pre-update copy goes first.
        crate::store::migrations::drop_backup_of(&conn)?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let state: Option<String> = tx
            .query_row("SELECT state FROM lexicon WHERE id = ?1", [id], |r| {
                r.get(0)
            })
            .optional()?;
        let others_live: bool = tx.query_row(
            "SELECT count(*) > 0 FROM lexicon_heard
             WHERE entry = ?1 AND heard <> ?2 AND pending = 0 AND off = 0",
            params![id, heard.trim()],
            |r| r.get(0),
        )?;
        match state.as_deref().map(state_from) {
            None => anyhow::bail!("that word is no longer in your list"),
            Some(WordState::Suggested) if !others_live => {
                tx.execute("UPDATE lexicon SET state = 'removed' WHERE id = ?1", [id])?;
            }
            Some(_) => {
                tx.execute(
                    "DELETE FROM lexicon_heard WHERE entry = ?1 AND heard = ?2",
                    params![id, heard.trim()],
                )?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// The active words that feed the replacement layer (kind replacement or both), with their live
    /// heard forms (t10 W2; pending ones wait for Keep, switched-off ones for the user's turn-on).
    pub fn words_active(&self) -> anyhow::Result<Vec<Entry>> {
        Ok(self
            .words()?
            .into_iter()
            .filter(|w| {
                w.state == WordState::Active
                    && matches!(w.kind, WordKind::Replacement | WordKind::Both)
            })
            .map(|w| Entry {
                id: w.id,
                heard: w
                    .heard
                    .into_iter()
                    .filter(|h| !w.pending.contains(h) && !w.off.contains(h))
                    .collect(),
                text: w.text,
            })
            .collect())
    }

    /// The spellings that go to the live stream as hotwords (t10 W3): active words of kind hotword
    /// or both, pinned first, then the most used, then the most recently used; at most `limit`. A
    /// learned word whose every heard form is switched off (decision 168) gives no boost either.
    pub fn hotwords(&self, limit: usize) -> anyhow::Result<Vec<String>> {
        let conn = self.conn();
        let mut st = conn.prepare(
            "SELECT text FROM lexicon l WHERE state = 'active' AND kind IN ('hotword', 'both')
             AND NOT (source IN ('draft', 'after_paste')
                 AND EXISTS (SELECT 1 FROM lexicon_heard h WHERE h.entry = l.id AND h.off = 1)
                 AND NOT EXISTS (SELECT 1 FROM lexicon_heard h WHERE h.entry = l.id AND h.off = 0))
             ORDER BY pinned DESC, hits DESC, coalesce(last_used, created) DESC, id LIMIT ?1",
        )?;
        let rows = st
            .query_map([i64::try_from(limit).unwrap_or(i64::MAX)], |r| r.get(0))?
            .collect::<rusqlite::Result<Vec<String>>>()?;
        Ok(rows)
    }

    /// Counts one use of a word (the replacement layer fired it, W2), which also stops its fade.
    pub fn word_used(&self, id: i64, now: DateTime<Utc>) -> anyhow::Result<()> {
        self.conn().execute(
            "UPDATE lexicon SET hits = hits + 1, last_used = ?2 WHERE id = ?1",
            params![id, ts(&now)],
        )?;
        Ok(())
    }

    /// Sends every unpinned active word unused for `FADE_DAYS` (or never used since it was made
    /// more than that ago) back to suggested. Nothing is deleted. Returns how many faded.
    pub fn words_fade(&self, now: DateTime<Utc>) -> anyhow::Result<usize> {
        let cutoff = ts(&(now - chrono::Duration::days(words::FADE_DAYS)));
        Ok(self.conn().execute(
            "UPDATE lexicon SET state = 'suggested'
             WHERE state = 'active' AND pinned = 0 AND coalesce(last_used, created) < ?1",
            [cutoff],
        )?)
    }

    /// The active words of kind hotword: they boost the recogniser and never replace, so the
    /// replacement layer only counts their use when said (VB's w-M3).
    pub fn words_spoken_only(&self) -> anyhow::Result<Vec<Entry>> {
        Ok(self
            .words()?
            .into_iter()
            .filter(|w| w.state == WordState::Active && w.kind == WordKind::Hotword)
            .map(|w| Entry {
                id: w.id,
                text: w.text,
                heard: Vec::new(),
            })
            .collect())
    }

    /// Decision 168 with the d217, d221, d222 and d228 rules (d225: one mechanism), once (settings
    /// key `D225_CHECKED_KEY`, its own since d229): the rules Whisper made live by itself before
    /// today's rule refused them are switched off, still listed; the Words screen turns one back
    /// on (`word_switch_on`).
    /// Those are an ordinary spelling of English words or numbers ("fifteen" -> "fifty", "15" ->
    /// "16"; `plain_spelling`) and one name learned as another ("Ian" -> "Amy"; `name_for_name`).
    /// A name learned from English-sounding words ("or even" -> "Oriven") stays live, so does a
    /// learned spelling of one name ("Orivne" -> "Oriven"), and so does a spelling stored with a
    /// capital letter from English sounds (Grace, Mark; d222).
    ///
    /// A form the list records as the user's (`live_by`, d221) stays live. Forms made live before
    /// that column have none, so the evidence is the count: only a second identical fix makes a
    /// form live on its own (corrections >= 2). A form the user typed in or imported has 0 and one
    /// kept at its first fix has 1, so they stay live; one kept and then fixed once more has 2 and
    /// is switched off (d221, option a: one tap brings it back). A form still waiting for Keep
    /// stays waiting.
    ///
    /// Nothing is deleted and no word's state changes. Returns how many were switched off; 0 on
    /// every later run, so a form the user turns back on stays on. One IMMEDIATE transaction
    /// (d213); nothing here logs or returns a word. The app runs it once at start on its own
    /// thread, so no start or paste waits for it (d197).
    pub fn words_check_real_pairs(&self) -> anyhow::Result<usize> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let done: bool = tx.query_row(
            "SELECT count(*) > 0 FROM settings WHERE key = ?1",
            [D225_CHECKED_KEY],
            |r| r.get(0),
        )?;
        if done {
            return Ok(0);
        }
        let mut st = tx.prepare(
            "SELECT h.id, h.heard, l.text FROM lexicon_heard h JOIN lexicon l ON l.id = h.entry
             WHERE h.off = 0 AND h.pending = 0 AND h.corrections >= 2 AND l.state != 'removed'
             AND h.live_by IS NOT 'user'",
        )?;
        let live = st
            .query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        drop(st);
        let mut off = 0;
        for (id, heard, text) in live {
            if plain_spelling(&heard, &text) || name_for_name(&heard, &text) {
                off += tx.execute("UPDATE lexicon_heard SET off = 1 WHERE id = ?1", [id])?;
            }
        }
        tx.execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2)
             ON CONFLICT (key) DO UPDATE SET value = excluded.value",
            params![D225_CHECKED_KEY, ts(&Utc::now())],
        )?;
        tx.commit()?;
        Ok(off)
    }

    /// The Words screen's turn-back-on control (decision 168): a switched-off heard form of this
    /// word is live again, the user's (`live_by`, d225), and the word is active. Refused for a
    /// removed word, or a form that isn't switched off.
    pub fn word_switch_on(&self, id: i64, heard: &str, now: DateTime<Utc>) -> anyhow::Result<()> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let state: Option<String> = tx
            .query_row("SELECT state FROM lexicon WHERE id = ?1", [id], |r| {
                r.get(0)
            })
            .optional()?;
        match state.as_deref().map(state_from) {
            None => anyhow::bail!("that word is no longer in your list"),
            Some(WordState::Removed) => anyhow::bail!("that word was removed; add it again first"),
            Some(_) => {}
        }
        let on = tx.execute(
            "UPDATE lexicon_heard SET off = 0, pending = 0, live_by = 'user'
             WHERE entry = ?1 AND heard = ?2 AND off = 1",
            params![id, heard.trim()],
        )?;
        anyhow::ensure!(on == 1, "that heard form isn't switched off");
        tx.execute(
            "UPDATE lexicon SET state = 'active', last_used = ?2 WHERE id = ?1",
            params![id, ts(&now)],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Imports the old custom-words setting once, as active words (decision 56). Skips what is
    /// already listed or can't be a word. Returns how many were added; 0 after the first time.
    pub fn words_import(&self, custom: &[String], now: DateTime<Utc>) -> anyhow::Result<usize> {
        let now = ts(&now);
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let done: bool = tx.query_row(
            "SELECT count(*) > 0 FROM settings WHERE key = ?1",
            [IMPORTED_KEY],
            |r| r.get(0),
        )?;
        if done {
            return Ok(0);
        }
        let mut added = 0;
        for word in custom {
            let Ok(text) = tidy(word) else { continue };
            if entry_by_text(&tx, &text)?.is_some() || owner_of(&tx, &text)?.is_some() {
                continue;
            }
            tx.execute(
                "INSERT INTO lexicon (text, source, state, created) VALUES (?1, 'import', 'active', ?2)",
                params![text, now],
            )?;
            added += 1;
        }
        tx.execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2)
             ON CONFLICT (key) DO UPDATE SET value = excluded.value",
            params![IMPORTED_KEY, now],
        )?;
        tx.commit()?;
        Ok(added)
    }

    /// Adds a checked pending-words file's entries (t10-5, `parse_pending`), all as pending:
    /// - a new word is suggested (source import), with every heard form pending;
    /// - a word already in the list keeps its state, spelling, kind and other forms, and gets only
    ///   the heard forms it lacks, pending;
    /// - a removed word (the user's "never learn this") gets nothing;
    /// - a heard form another word owns, or that is itself a spelling in the list, is skipped.
    ///
    /// Nothing goes live without the user's Keep. Running it again adds nothing.
    pub fn words_import_pending(
        &self,
        entries: &[PendingWord],
        now: DateTime<Utc>,
    ) -> anyhow::Result<Imported> {
        let now = ts(&now);
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let mut done = Imported::default();
        for e in entries {
            let id = match entry_by_text(&tx, &e.text)? {
                Some((_, WordState::Removed)) => {
                    done.skipped += e.heard.len();
                    continue;
                }
                Some((id, _)) => id,
                None => {
                    tx.execute(
                        "INSERT INTO lexicon (text, kind, source, state, created)
                         VALUES (?1, ?2, 'import', 'suggested', ?3)",
                        params![e.text, kind_str(e.kind), now],
                    )?;
                    done.words += 1;
                    tx.last_insert_rowid()
                }
            };
            for h in &e.heard {
                if owner_of(&tx, h)?.is_some() || entry_by_text(&tx, h)?.is_some() {
                    done.skipped += 1;
                    continue;
                }
                tx.execute(
                    "INSERT INTO lexicon_heard (entry, heard, corrections, pending, created)
                     VALUES (?1, ?2, 0, 1, ?3)",
                    params![id, h, now],
                )?;
                done.heard += 1;
            }
        }
        tx.commit()?;
        Ok(done)
    }
}

/// One word of a pending-words file, checked (`parse_pending`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingWord {
    pub text: String,
    pub kind: WordKind,
    pub heard: Vec<String>,
}

/// What `Db::words_import_pending` did: new words, new pending heard forms, and heard forms skipped
/// (already listed, or of a removed word).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Imported {
    pub words: usize,
    pub heard: usize,
    pub skipped: usize,
}

/// The most entries, and heard forms per entry, a pending-words file may hold.
pub const MAX_PENDING_ENTRIES: usize = 200;
pub const MAX_PENDING_HEARD: usize = 20;

#[derive(serde::Deserialize)]
struct PendingFile {
    entries: Vec<PendingFileEntry>,
}

#[derive(serde::Deserialize)]
struct PendingFileEntry {
    text: String,
    heard: Vec<String>,
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    state: Option<String>,
}

/// Parses and checks a pending-words file (t10-5; t10.md section 1's schema: `entries`, each with
/// `text`, `heard`, and optionally `kind` and `state`; other keys are ignored). Each spelling and
/// heard form must be a valid word (`words::tidy`), with at least one heard form, neither made only
/// of common words; a heard form isn't its own spelling; `kind` is hotword, replacement or both
/// (both by default); `state`, if given, is "suggested". Any problem rejects the whole file. The
/// reasons name entries by number, never by their words.
pub fn parse_pending(json: &str) -> anyhow::Result<Vec<PendingWord>> {
    // Only the line and kind of error: serde's own message can quote a value, which may be a word.
    let file: PendingFile = serde_json::from_str(json).map_err(|e| {
        anyhow::anyhow!(
            "not a pending-words file ({:?} error on line {})",
            e.classify(),
            e.line()
        )
    })?;
    anyhow::ensure!(!file.entries.is_empty(), "the file has no entries");
    anyhow::ensure!(
        file.entries.len() <= MAX_PENDING_ENTRIES,
        "the file has more than {MAX_PENDING_ENTRIES} entries"
    );
    let mut out: Vec<PendingWord> = Vec::new();
    for (n, e) in file.entries.into_iter().enumerate() {
        let n = n + 1;
        let bad = |why: &str| anyhow::anyhow!("entry {n}: {why}");
        let text = tidy(&e.text).map_err(|w| bad(&w.to_string()))?;
        if words::all_common(&text) {
            return Err(bad("the spelling is only common words"));
        }
        let kind = match e.kind.as_deref() {
            None | Some("both") => WordKind::Both,
            Some("hotword") => WordKind::Hotword,
            Some("replacement") => WordKind::Replacement,
            Some(_) => return Err(bad("kind is not hotword, replacement or both")),
        };
        if e.state.as_deref().is_some_and(|s| s != "suggested") {
            return Err(bad(
                "state must be suggested: nothing goes live without the user's Keep",
            ));
        }
        if e.heard.is_empty() || e.heard.len() > MAX_PENDING_HEARD {
            return Err(bad("it needs 1 to 20 heard forms"));
        }
        let mut heard: Vec<String> = Vec::new();
        for h in &e.heard {
            let h = tidy(h).map_err(|w| bad(&w.to_string()))?;
            if words::all_common(&h) {
                return Err(bad("a heard form is only common words"));
            }
            if same(&h, &text) {
                return Err(bad("a heard form is the spelling itself"));
            }
            // vc-hunt-L24: it could never match; the import writes forms past `set_heard`'s check.
            if edge_punctuation(&h) {
                return Err(bad(
                    "a heard form has punctuation at a word's edge or ends in 's",
                ));
            }
            if !heard.iter().any(|o| same(o, &h)) {
                heard.push(h);
            }
        }
        if out.iter().any(|o| same(&o.text, &text)) {
            return Err(bad("the spelling is listed twice"));
        }
        out.push(PendingWord { text, kind, heard });
    }
    Ok(out)
}

/// The hidden `--import-words-pending <file>` (t10-5): checks the file, then adds it as pending to
/// the word list in `data_dir`'s whisper.db. A file that fails the check writes nothing, not even
/// the database.
pub fn import_pending_file(
    data_dir: &std::path::Path,
    file: &std::path::Path,
) -> anyhow::Result<Imported> {
    let json =
        std::fs::read_to_string(file).map_err(|e| anyhow::anyhow!("the file didn't read: {e}"))?;
    let entries = parse_pending(&json)?;
    let db = Db::open(data_dir, &super::user_docs_dir())?;
    db.words_import_pending(&entries, Utc::now())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::db::tests::temp_db;
    use chrono::TimeZone;
    use whisper_ai::words::replace::{replace, Lexicon};

    fn at(day: i64) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 1, 1, 9, 0, 0).unwrap() + chrono::Duration::days(day)
    }

    /// The Operator's seed shape (t10-5): the four entries the user agreed to pre-fill.
    const SEED: &str = r#"{
      "about": "test copy of the shape",
      "entries": [
        {"text": "Oriven", "heard": ["Orovaj", "orevage", "orovage"], "kind": "both",
         "source": "import", "state": "suggested", "evidence": "ignored"},
        {"text": "Tauri", "heard": ["Tori"], "kind": "both", "source": "import", "state": "suggested"},
        {"text": "sherpa-onnx", "heard": ["Sherpa Onyx"], "kind": "both", "source": "import",
         "state": "suggested"},
        {"text": "llama.cpp", "heard": ["Lama dot Cpp", "Lama.cpp"], "kind": "replacement",
         "source": "import", "state": "suggested"}
      ],
      "seen_but_not_recommended": [{"text": "Vulkan", "heard": "Balkan"}]
    }"#;

    /// t10-5: the seed goes in as pending only; nothing replaces or boosts before a Keep.
    #[test]
    fn the_seed_goes_in_pending_only() {
        let (db, _tmp) = temp_db();
        let entries = parse_pending(SEED).unwrap();
        assert_eq!(
            db.words_import_pending(&entries, at(0)).unwrap(),
            Imported {
                words: 4,
                heard: 7,
                skipped: 0
            }
        );
        let all = db.words().unwrap();
        assert_eq!(all.len(), 4);
        for w in &all {
            assert_eq!(
                (w.state, w.source),
                (WordState::Suggested, WordSource::Import),
                "{w:?}"
            );
            assert_eq!(w.pending, w.heard, "{w:?}");
        }
        let llama = all.iter().find(|w| w.text == "llama.cpp").unwrap();
        assert_eq!(llama.kind, WordKind::Replacement);
        assert_eq!(llama.heard, strings(&["Lama dot Cpp", "Lama.cpp"]));
        assert!(db.words_active().unwrap().is_empty());
        assert!(db.hotwords(50).unwrap().is_empty());
        // Keep makes one heard form live; the others stay pending.
        let k = all.iter().find(|w| w.text == "Oriven").unwrap();
        db.word_keep(k.id, "orevage", at(1)).unwrap();
        assert_eq!(
            db.words_active().unwrap(),
            vec![Entry {
                id: k.id,
                text: "Oriven".into(),
                heard: strings(&["orevage"]),
            }]
        );
    }

    /// t10-5 (the CoS's ruling on VB L2): Keep all makes a seeded word and every pending form of it
    /// live in one go; a removed word is refused and left as it is.
    #[test]
    fn keep_all_makes_the_word_and_its_pending_forms_live() {
        let (db, _tmp) = temp_db();
        db.words_import_pending(&parse_pending(SEED).unwrap(), at(0))
            .unwrap();
        let all = db.words().unwrap();
        let k = all.iter().find(|w| w.text == "Oriven").unwrap().id;
        let t = all.iter().find(|w| w.text == "Tauri").unwrap().id;
        db.word_keep_all(k, at(1)).unwrap();
        let w = db.word(k).unwrap().unwrap();
        assert_eq!((w.state, w.pending.len()), (WordState::Active, 0));
        assert_eq!(
            db.words_active().unwrap(),
            vec![Entry {
                id: k,
                text: "Oriven".into(),
                heard: strings(&["Orovaj", "orevage", "orovage"]),
            }]
        );
        // The other seeded words are untouched.
        assert_eq!(db.word(t).unwrap().unwrap().state, WordState::Suggested);
        // VC t10-5 L2: an active word is refused, and nothing changes.
        let s = all.iter().find(|w| w.text == "sherpa-onnx").unwrap().id;
        db.word_keep(s, "Sherpa Onyx", at(2)).unwrap();
        for id in [k, s] {
            let before = db.word(id).unwrap().unwrap();
            assert!(db.word_keep_all(id, at(5)).is_err(), "already kept");
            assert_eq!(db.word(id).unwrap().unwrap(), before);
        }
        let u = db.word_add("Vulkan", &[], at(2)).unwrap();
        assert!(
            db.word_keep_all(u, at(5)).is_err(),
            "a typed word is active"
        );
        db.word_set_state(t, WordState::Removed, at(2)).unwrap();
        assert!(db.word_keep_all(t, at(3)).is_err());
        let tw = db.word(t).unwrap().unwrap();
        assert_eq!(
            (tw.state, tw.pending),
            (WordState::Removed, strings(&["Tori"]))
        );
        assert!(db.word_keep_all(9999, at(3)).is_err());
    }

    /// t10-5 (the CoS): the user keeps Oriven but drops "orovage"; only that pending form goes.
    #[test]
    fn dropping_a_pending_form_leaves_the_word_and_its_live_forms() {
        let (db, _tmp) = temp_db();
        db.words_import_pending(&parse_pending(SEED).unwrap(), at(0))
            .unwrap();
        let k = db
            .words()
            .unwrap()
            .into_iter()
            .find(|w| w.text == "Oriven")
            .unwrap()
            .id;
        db.word_keep(k, "Orovaj", at(1)).unwrap();
        db.word_drop_pending(k, "OROVAGE").unwrap();
        let w = db.word(k).unwrap().unwrap();
        assert_eq!(
            (w.state, w.heard, w.pending),
            (
                WordState::Active,
                strings(&["Orovaj", "orevage"]),
                strings(&["orevage"])
            )
        );
        // A live form isn't dropped here, nor one that's gone or another word's.
        assert!(db.word_drop_pending(k, "Orovaj").is_err());
        assert!(db.word_drop_pending(k, "orovage").is_err());
        let t = db
            .words()
            .unwrap()
            .into_iter()
            .find(|w| w.text == "Tauri")
            .unwrap()
            .id;
        assert!(db.word_drop_pending(t, "orevage").is_err());
        assert_eq!(
            db.word(k).unwrap().unwrap().heard,
            strings(&["Orovaj", "orevage"])
        );
        assert_eq!(db.words_active().unwrap()[0].heard, strings(&["Orovaj"]));
    }

    /// t10-5: running the import twice adds nothing.
    #[test]
    fn the_pending_import_is_idempotent() {
        let (db, _tmp) = temp_db();
        let entries = parse_pending(SEED).unwrap();
        db.words_import_pending(&entries, at(0)).unwrap();
        let before = db.words().unwrap();
        assert_eq!(
            db.words_import_pending(&entries, at(1)).unwrap(),
            Imported {
                words: 0,
                heard: 0,
                skipped: 7
            }
        );
        assert_eq!(db.words().unwrap(), before);
    }

    /// t10-5: the user's own entries are left as they are; a removed word gets nothing.
    #[test]
    fn the_pending_import_leaves_the_users_words_alone() {
        let (db, _tmp) = temp_db();
        let k = db
            .word_add("Oriven", &strings(&["Orivage", "orovage"]), at(0))
            .unwrap();
        db.word_update(k, "Oriven", &strings(&["Orivage", "orovage"]), true, at(0))
            .unwrap();
        let t = db.word_add("Tauri", &[], at(0)).unwrap();
        db.word_set_state(t, WordState::Removed, at(0)).unwrap();
        let entries = parse_pending(SEED).unwrap();
        let done = db.words_import_pending(&entries, at(1)).unwrap();
        // Oriven: two new pending forms ("orovage" was already the user's); Tauri: none;
        // sherpa-onnx and llama.cpp: new.
        assert_eq!(
            done,
            Imported {
                words: 2,
                heard: 5,
                skipped: 2
            }
        );
        let kw = db.word(k).unwrap().unwrap();
        assert_eq!(
            (kw.state, kw.source, kw.pinned, kw.kind),
            (WordState::Active, WordSource::Manual, true, WordKind::Both)
        );
        assert_eq!(
            kw.heard,
            strings(&["Orivage", "orovage", "Orovaj", "orevage"])
        );
        assert_eq!(kw.pending, strings(&["Orovaj", "orevage"]));
        let tw = db.word(t).unwrap().unwrap();
        assert_eq!((tw.state, tw.heard), (WordState::Removed, vec![]));
        // The live replacements are only the user's own.
        assert_eq!(
            db.words_active().unwrap()[0].heard,
            strings(&["Orivage", "orovage"])
        );
    }

    /// t10-5: a file that fails the check is rejected whole, and the reasons name no word.
    #[test]
    fn a_bad_pending_file_is_rejected_whole() {
        let entry = |text: &str, heard: &str, extra: &str| {
            format!(
                r#"{{"entries": [{{"text": "Tauri", "heard": ["Torai"]}}, {{"text": {text}, "heard": {heard}{extra}}}]}}"#
            )
        };
        for (json, why) in [
            ("not json".to_string(), "malformed"),
            (r#"{"entries": []}"#.to_string(), "no entries"),
            (r#"{"words": []}"#.to_string(), "no entries key"),
            (
                entry(r#""Oriven""#, r#""Orovaj""#, ""),
                "heard isn't a list",
            ),
            (entry(r#""Oriven""#, "[]", ""), "no heard form"),
            (
                entry(r#""Oriven""#, r#"["flow"]"#, ""),
                "a common-word heard form",
            ),
            (
                entry(r#""Oriven""#, r#"["whisper flow"]"#, ""),
                "a common-words heard phrase",
            ),
            (
                entry(r#""Whisper Flow""#, r#"["Wispr Flow"]"#, ""),
                "a common-words spelling",
            ),
            (
                entry(r#""Oriven""#, r#"["oriven"]"#, ""),
                "the spelling as a heard form",
            ),
            // vc-hunt-L24: neither could ever match a transcript's words.
            (
                entry(r#""Oriven""#, r#"["Orovaj's"]"#, ""),
                "a heard form ending in 's",
            ),
            (
                entry(r#""Oriven""#, r#"["(Orovaj)"]"#, ""),
                "punctuation at a heard form's edge",
            ),
            (
                entry(r#""Oriven""#, r#"["Orovaj"]"#, r#", "state": "active""#),
                "live state",
            ),
            (
                entry(r#""Oriven""#, r#"["Orovaj"]"#, r#", "kind": "magic""#),
                "unknown kind",
            ),
            (entry(r#""tauri""#, r#"["Tory"]"#, ""), "a spelling twice"),
            (entry(r#""   ""#, r#"["Orovaj"]"#, ""), "an empty spelling"),
            (
                entry(r#""a b c d e""#, r#"["Orovaj"]"#, ""),
                "a spelling too long",
            ),
        ] {
            let err = parse_pending(&json).expect_err(why).to_string();
            for word in ["Oriven", "Orovaj", "flow", "Whisper", "Tauri", "Tory"] {
                assert!(!err.contains(word), "{why}: {err}");
            }
        }
    }

    /// t10-5: the CLI path checks the file before it opens the database, so a bad file writes
    /// nothing at all; a good one lands pending.
    #[test]
    fn the_import_file_writes_nothing_when_rejected() {
        let tmp = tempfile::TempDir::new().unwrap();
        let data = tmp.path().join("data");
        let bad = tmp.path().join("bad.json");
        std::fs::write(
            &bad,
            r#"{"entries": [{"text": "Oriven", "heard": ["flow"]}]}"#,
        )
        .unwrap();
        assert!(import_pending_file(&data, &bad).is_err());
        assert!(!data.exists(), "no database was made");
        assert!(import_pending_file(&data, &tmp.path().join("missing.json")).is_err());
        let good = tmp.path().join("seed.json");
        std::fs::write(&good, SEED).unwrap();
        assert_eq!(import_pending_file(&data, &good).unwrap().words, 4);
        assert_eq!(import_pending_file(&data, &good).unwrap().heard, 0);
    }

    fn strings(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    fn only(db: &Db) -> WordRow {
        let all = db.words().unwrap();
        assert_eq!(all.len(), 1, "{all:?}");
        all.into_iter().next().unwrap()
    }

    /// No word is seeded: "Whisper Flow" stays as spoken unless the user adds an entry (CoS).
    #[test]
    fn a_new_list_is_empty() {
        let (db, _tmp) = temp_db();
        assert!(db.words().unwrap().is_empty());
        assert!(db.words_active().unwrap().is_empty());
        assert!(db.hotwords(50).unwrap().is_empty());
    }

    #[test]
    fn a_typed_word_is_active_with_its_heard_forms() {
        let (db, _tmp) = temp_db();
        let id = db
            .word_add(
                "  Oriven ",
                &strings(&["Orivage", "orivich", "oriven", "Orivich", " Or  Ivvik "]),
                at(0),
            )
            .unwrap();
        let w = only(&db);
        assert_eq!(w.id, id);
        assert_eq!(w.text, "Oriven");
        // The spelling itself and a repeat in another case aren't heard forms; spaces are tidied.
        assert_eq!(w.heard, strings(&["Orivage", "orivich", "Or Ivvik"]));
        assert_eq!(
            (w.kind, w.source, w.state, w.pinned, w.hits),
            (
                WordKind::Both,
                WordSource::Manual,
                WordState::Active,
                false,
                0
            )
        );
        assert_eq!(db.word(id).unwrap(), Some(w));
    }

    #[test]
    fn duplicates_and_owned_heard_forms_are_refused_without_quoting() {
        let (db, _tmp) = temp_db();
        db.word_add("Oriven", &strings(&["Orivage"]), at(0))
            .unwrap();
        let e = db.word_add("oriven", &[], at(0)).unwrap_err().to_string();
        assert!(!e.to_lowercase().contains("oriven"), "{e}");
        let e = db
            .word_add("Tauri", &strings(&["orivage"]), at(0))
            .unwrap_err()
            .to_string();
        assert!(!e.to_lowercase().contains("orivage"), "{e}");
        assert_eq!(db.words().unwrap().len(), 1, "nothing half added");
        assert!(db.word_add("   ", &[], at(0)).is_err());
        assert!(db.word_add("a b c d e", &[], at(0)).is_err());
    }

    #[test]
    fn update_replaces_spelling_heard_forms_and_pin() {
        let (db, _tmp) = temp_db();
        let id = db
            .word_add("Tauri", &strings(&["Tori", "Torai"]), at(0))
            .unwrap();
        let other = db.word_add("Vulkan", &strings(&["volcan"]), at(0)).unwrap();
        db.word_update(id, "Tauri", &strings(&["Torai", "Tow ray"]), true, at(1))
            .unwrap();
        let w = db.word(id).unwrap().unwrap();
        assert_eq!(w.heard, strings(&["Torai", "Tow ray"]));
        assert!(w.pinned);
        // Another word's spelling or heard form is refused, and nothing changes.
        assert!(db.word_update(id, "vulkan", &[], false, at(1)).is_err());
        assert!(db
            .word_update(id, "Tauri", &strings(&["Volcan"]), false, at(1))
            .is_err());
        assert_eq!(db.word(id).unwrap().unwrap(), w);
        assert!(db.word_update(9999, "Gone", &[], false, at(1)).is_err());
        assert_eq!(db.word(other).unwrap().unwrap().heard, strings(&["volcan"]));
    }

    /// d213 (vc-1a2-deferred-tx-H1): holds whisper.db's write lock from another connection for
    /// 300 ms, as a meeting delete's clean-up does; returns once it is held.
    fn hold_write_lock(tmp: &std::path::Path) -> std::thread::JoinHandle<()> {
        let path = tmp.join("data").join("whisper.db");
        let (locked, wait) = std::sync::mpsc::channel();
        let holder = std::thread::spawn(move || {
            let c = rusqlite::Connection::open(&path).unwrap();
            c.execute_batch("BEGIN IMMEDIATE").unwrap();
            locked.send(()).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(300));
            c.execute_batch("COMMIT").unwrap();
        });
        wait.recv().unwrap();
        holder
    }

    /// d213: a word the user types while another write holds whisper.db waits for it and is kept.
    /// Each word write that reads first begins IMMEDIATE: SQLite never waits on a DEFERRED
    /// transaction's read-to-write upgrade and fails it at once with "database is locked".
    #[test]
    fn d213_a_word_added_while_another_write_holds_the_db_waits_and_is_kept() {
        let (db, tmp) = temp_db();
        let held = hold_write_lock(tmp.path());
        let added = db.word_add("Quillfeather", &[], at(0));
        held.join().unwrap();
        assert!(added.is_ok(), "{added:?}");
        assert_eq!(only(&db).text, "Quillfeather");
    }

    /// d213: a word's change made while another write holds whisper.db waits and is kept.
    #[test]
    fn d213_a_word_changed_while_another_write_holds_the_db_waits_and_is_kept() {
        let (db, tmp) = temp_db();
        let id = db.word_add("Quillfeather", &[], at(0)).unwrap();
        let held = hold_write_lock(tmp.path());
        let changed = db.word_update(id, "Quillfeathers", &[], true, at(1));
        held.join().unwrap();
        assert!(changed.is_ok(), "{changed:?}");
        let w = only(&db);
        assert_eq!((w.text.as_str(), w.pinned), ("Quillfeathers", true));
    }

    /// d213: a dictation correction learned while another write holds whisper.db waits and is
    /// kept.
    #[test]
    fn d213_a_correction_learned_while_another_write_holds_the_db_waits_and_is_kept() {
        let (db, tmp) = temp_db();
        let held = hold_write_lock(tmp.path());
        let learned = db.word_learn("Orivage", "Oriven", WordSource::Draft, at(0));
        held.join().unwrap();
        assert!(matches!(learned, Ok(Learned::Suggested(_))), "{learned:?}");
        assert_eq!(only(&db).text, "Oriven");
    }

    /// d213: Keep on a "Learned" notice while another write holds whisper.db waits and is kept
    /// (it writes first, so it already waited; kept with the others).
    #[test]
    fn d213_a_keep_while_another_write_holds_the_db_waits_and_is_kept() {
        let (db, tmp) = temp_db();
        let Learned::Suggested(id) = db
            .word_learn("Orivage", "Oriven", WordSource::Draft, at(0))
            .unwrap()
        else {
            panic!("not suggested")
        };
        let held = hold_write_lock(tmp.path());
        let kept = db.word_keep(id, "Orivage", at(1));
        held.join().unwrap();
        assert!(kept.is_ok(), "{kept:?}");
        assert_eq!(only(&db).state, WordState::Active);
    }

    /// d213: Keep all while another write holds whisper.db waits and is kept.
    #[test]
    fn d213_a_keep_all_while_another_write_holds_the_db_waits_and_is_kept() {
        let (db, tmp) = temp_db();
        let Learned::Suggested(id) = db
            .word_learn("Orivage", "Oriven", WordSource::Draft, at(0))
            .unwrap()
        else {
            panic!("not suggested")
        };
        let held = hold_write_lock(tmp.path());
        let kept = db.word_keep_all(id, at(1));
        held.join().unwrap();
        assert!(kept.is_ok(), "{kept:?}");
        assert_eq!(only(&db).state, WordState::Active);
    }

    /// d213: Undo on a "Learned" notice while another write holds whisper.db waits and is kept.
    #[test]
    fn d213_an_undo_while_another_write_holds_the_db_waits_and_is_kept() {
        let (db, tmp) = temp_db();
        let Learned::Suggested(id) = db
            .word_learn("Orivage", "Oriven", WordSource::Draft, at(0))
            .unwrap()
        else {
            panic!("not suggested")
        };
        let held = hold_write_lock(tmp.path());
        let undone = db.word_undo(id, "Orivage");
        held.join().unwrap();
        assert!(undone.is_ok(), "{undone:?}");
        assert_eq!(db.word(id).unwrap().unwrap().state, WordState::Removed);
    }

    /// d213: the one-time import of the old custom words, while another write holds whisper.db,
    /// waits and is kept.
    #[test]
    fn d213_the_custom_words_import_while_another_write_holds_the_db_waits_and_is_kept() {
        let (db, tmp) = temp_db();
        let held = hold_write_lock(tmp.path());
        let imported = db.words_import(&strings(&["Tauri"]), at(0));
        held.join().unwrap();
        assert_eq!(imported.ok(), Some(1));
        assert_eq!(only(&db).text, "Tauri");
    }

    /// d213: the seed's pending import while another write holds whisper.db waits and is kept.
    #[test]
    fn d213_a_pending_import_while_another_write_holds_the_db_waits_and_is_kept() {
        let (db, tmp) = temp_db();
        let entries = parse_pending(SEED).unwrap();
        let held = hold_write_lock(tmp.path());
        let imported = db.words_import_pending(&entries, at(0));
        held.join().unwrap();
        assert!(imported.is_ok(), "{imported:?}");
        assert_eq!(db.words().unwrap().len(), 4);
    }

    /// d213: a word write that still fails (here the database refuses it, as a full disk would)
    /// returns its error, which the Words page shows with the word (`Words.tsx`), and stores none
    /// of it: it never vanishes silently.
    #[test]
    fn d213_a_word_write_that_still_fails_says_why_and_stores_nothing() {
        let (db, _tmp) = temp_db();
        db.with_conn(|c| {
            Ok(c.execute_batch(
                "CREATE TRIGGER refuse_words BEFORE INSERT ON lexicon
                 BEGIN SELECT RAISE(FAIL, 'disk full'); END;",
            )?)
        })
        .unwrap();
        let added = db.word_add("Quillfeather", &[], at(0));
        let why = format!("{:#}", added.expect_err("the add failed"));
        assert!(why.contains("disk full"), "{why}");
        assert!(db.words().unwrap().is_empty());
    }

    #[test]
    fn one_correction_suggests_and_a_second_identical_one_activates() {
        let (db, _tmp) = temp_db();
        let Learned::Suggested(id) = db
            .word_learn("Orivage", "Oriven", WordSource::Draft, at(0))
            .unwrap()
        else {
            panic!("not suggested")
        };
        let w = only(&db);
        assert_eq!(
            (w.state, w.source, w.heard.clone()),
            (
                WordState::Suggested,
                WordSource::Draft,
                strings(&["Orivage"])
            )
        );
        // Another heard form once is still one correction of it.
        assert_eq!(
            db.word_learn("Orivich", "Oriven", WordSource::Draft, at(1))
                .unwrap(),
            Learned::Suggested(id)
        );
        assert_eq!(
            db.word_learn("orivage", "oriven", WordSource::AfterPaste, at(2))
                .unwrap(),
            Learned::Activated(id)
        );
        let w = only(&db);
        assert_eq!(w.state, WordState::Active);
        // Orivich was seen once: still pending; Orivage went live.
        assert_eq!(w.pending, strings(&["Orivich"]));
        assert_eq!(db.words_active().unwrap()[0].heard, strings(&["Orivage"]));
        assert_eq!(
            db.word_learn("Orivage", "Oriven", WordSource::Draft, at(3))
                .unwrap(),
            Learned::Known(id)
        );
        // A new heard form on an active word waits too.
        assert_eq!(
            db.word_learn("Or Ivvik", "Oriven", WordSource::Draft, at(4))
                .unwrap(),
            Learned::Suggested(id)
        );
        assert_eq!(only(&db).heard.len(), 3);
        assert_eq!(only(&db).pending, strings(&["Orivich", "Or Ivvik"]));
    }

    /// VB t10-3 M2: one slip on an active word ("Erin" fixed to "Oriven" once) never starts
    /// replacing a real name. Undo takes only that heard form back; the word stays.
    #[test]
    fn a_slip_on_an_active_word_stays_pending() {
        let (db, _tmp) = temp_db();
        let id = db
            .word_add("Oriven", &strings(&["Orivage"]), at(0))
            .unwrap();
        assert_eq!(
            db.word_learn("Erin", "Oriven", WordSource::Draft, at(1))
                .unwrap(),
            Learned::Suggested(id)
        );
        assert_eq!(db.words_active().unwrap()[0].heard, strings(&["Orivage"]));
        db.word_undo(id, "erin").unwrap();
        let w = db.word(id).unwrap().unwrap();
        assert_eq!(
            (w.state, w.heard, w.pending),
            (WordState::Active, strings(&["Orivage"]), vec![])
        );
        // Taught again, twice, it goes live on its own.
        db.word_learn("Erin", "Oriven", WordSource::Draft, at(2))
            .unwrap();
        assert_eq!(
            db.word_learn("Erin", "Oriven", WordSource::Draft, at(3))
                .unwrap(),
            Learned::Activated(id)
        );
        assert_eq!(
            db.words_active().unwrap()[0].heard,
            strings(&["Orivage", "Erin"])
        );
    }

    /// CoS ruling on VB t10-3 W5-M1: a content change is no mishearing, and a common word is never
    /// the thing learned from.
    #[test]
    fn content_changes_and_common_originals_teach_nothing() {
        let (db, _tmp) = temp_db();
        for (heard, text) in [
            ("Sam", "Jo"),
            ("Greg", "Laura"),
            ("Tuesday", "Friday"),
            ("python", "javascript"),
            ("the", "Oriven"),
            ("Monday", "Sunday"),
        ] {
            assert_eq!(
                db.word_learn(heard, text, WordSource::Draft, at(0))
                    .unwrap(),
                Learned::Refused,
                "{heard} -> {text}"
            );
        }
        assert!(db.words().unwrap().is_empty());
    }

    /// vb-hunt-w-H1: only the 625-word common list was refused, so an edit between two ordinary
    /// English words that sound alike ("fifteen" -> "fifty") passed `close`, and a second identical
    /// fix made it live: every later "fifteen" was written "fifty". An English word on either side
    /// (the 80k guard list) teaches nothing now; a name, on the guard list or not, still does.
    #[test]
    fn ordinary_english_words_are_never_learned_as_mishearings() {
        let (db, _tmp) = temp_db();
        for (heard, text) in [
            // English on one side only: the other is no real word, so decision 168's guard lets
            // these through and only the English-word one refuses them.
            ("dessert", "Dessart"),
            ("Fiftean", "fifteen"),
            ("fifteen", "fifty"),
            ("effect", "affect"),
            ("desert", "dessert"),
            ("thirteen", "thirty"),
            ("fifteen dollars", "fifty dollars"),
        ] {
            for n in 0..2 {
                assert_eq!(
                    db.word_learn(heard, text, WordSource::Draft, at(n))
                        .unwrap(),
                    Learned::Refused,
                    "{heard} -> {text}, fix {}",
                    n + 1
                );
            }
        }
        assert!(db.words().unwrap().is_empty(), "nothing suggested or live");
        // The name path: a mishearing of a name is still learned.
        assert!(matches!(
            db.word_learn("Torai", "Tauri", WordSource::Draft, at(3))
                .unwrap(),
            Learned::Suggested(_)
        ));
    }

    /// A rule as a build before vb-hunt-w-H1 stored it: `heard` -> `text` on an active word from
    /// `source`, taught by `corrections` identical fixes, live or pending. An older database has
    /// had no one-time check yet. Returns the word's id.
    fn old_rule(
        db: &Db,
        text: &str,
        source: &str,
        heard: &str,
        corrections: i64,
        live: bool,
    ) -> i64 {
        let conn = db.conn();
        conn.execute("DELETE FROM settings WHERE key = ?1", [D225_CHECKED_KEY])
            .unwrap();
        conn.execute(
            "INSERT INTO lexicon (text, source, state, created) VALUES (?1, ?2, 'active', ?3)",
            params![text, source, ts(&at(0))],
        )
        .unwrap();
        let id = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO lexicon_heard (entry, heard, corrections, pending, created)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![id, heard, corrections, !live, ts(&at(0))],
        )
        .unwrap();
        id
    }

    /// Whether `heard` is replaced in dictations now (a live heard form of an active word).
    fn replaces(db: &Db, heard: &str) -> bool {
        db.words_active()
            .unwrap()
            .iter()
            .any(|e| e.heard.iter().any(|h| h == heard))
    }

    /// d217 (orchestrator, option b) in d168's one pass (d225): rules Whisper learned by itself
    /// before the w-H1 fix to an ordinary English spelling are switched off, once, and stay listed.
    /// Only a form a second identical fix made live counts (corrections >= 2): one the user typed
    /// in (0), imported (0) or kept with Keep at its first fix (1) stays live, and so does a name.
    /// Nothing is deleted.
    #[test]
    fn d217_only_english_rules_whisper_made_live_by_itself_go_back_to_pending() {
        let (db, _tmp) = temp_db();
        // Learned by itself: a second identical fix made each live.
        let fifty = old_rule(&db, "fifty", "draft", "fifteen", 2, true);
        old_rule(&db, "thirty", "after_paste", "thirteen", 3, true);
        // A name learned by itself is not an English rule.
        old_rule(&db, "Tauri", "draft", "Torai", 2, true);
        // The user typed it in.
        db.word_add("affect", &strings(&["effect"]), at(1)).unwrap();
        // The user kept it at its first fix.
        let dessert = old_rule(&db, "dessert", "draft", "desert", 1, false);
        db.word_keep(dessert, "desert", at(1)).unwrap();
        // Imported, then kept.
        let imported = db
            .words_import_pending(
                &[PendingWord {
                    text: "disk".into(),
                    kind: WordKind::Both,
                    heard: strings(&["desk"]),
                }],
                at(1),
            )
            .unwrap();
        assert_eq!(imported.words, 1);
        let disk = db
            .words()
            .unwrap()
            .into_iter()
            .find(|w| w.text == "disk")
            .unwrap()
            .id;
        db.word_keep_all(disk, at(1)).unwrap();
        let before = db.words().unwrap();

        let paused = db.words_check_real_pairs().unwrap();

        assert!(
            !replaces(&db, "fifteen"),
            "fifteen -> fifty, learned by itself, must be paused"
        );
        assert!(
            !replaces(&db, "thirteen"),
            "thirteen -> thirty, learned by itself"
        );
        assert_eq!(paused, 2, "the count the notice shows");
        for heard in ["Torai", "effect", "desert", "desk"] {
            assert!(replaces(&db, heard), "{heard} stays live");
        }
        // Nothing deleted: the same words, each with the same heard forms; fifteen is listed as
        // switched off, for the Words screen's turn-back-on button (d225).
        let after = db.words().unwrap();
        assert_eq!(
            after
                .iter()
                .map(|w| (&w.text, &w.heard, w.state))
                .collect::<Vec<_>>(),
            before
                .iter()
                .map(|w| (&w.text, &w.heard, w.state))
                .collect::<Vec<_>>()
        );
        let w = after.iter().find(|w| w.id == fifty).unwrap();
        assert_eq!(w.off, strings(&["fifteen"]), "listed as switched off");
        assert!(w.pending.is_empty(), "off, not pending");
    }

    /// d217: the pass runs once. A rule the user approves again after it stays approved at the
    /// next start, and that start pauses nothing.
    #[test]
    fn d217_the_pass_runs_once_and_a_second_approval_stays() {
        let (db, _tmp) = temp_db();
        let fifty = old_rule(&db, "fifty", "draft", "fifteen", 2, true);
        assert_eq!(
            db.words_check_real_pairs().unwrap(),
            1,
            "the first start pauses fifteen -> fifty"
        );
        assert!(!replaces(&db, "fifteen"));
        db.word_switch_on(fifty, "fifteen", at(2)).unwrap();
        assert!(replaces(&db, "fifteen"), "the user turned it back on");
        // The next start.
        assert_eq!(
            db.words_check_real_pairs().unwrap(),
            0,
            "a second start pauses nothing"
        );
        assert!(replaces(&db, "fifteen"), "the user's approval stays");
    }

    /// d221 (orchestrator, option a): a form the user kept at its first fix and then fixed once
    /// more has the count of one Whisper made live (2), and the old list can't tell them apart: it
    /// is paused once. Kept again, it stays kept.
    #[test]
    fn d221_a_form_kept_then_fixed_again_is_paused_once() {
        let (db, _tmp) = temp_db();
        let dessert = old_rule(&db, "dessert", "draft", "desert", 1, false);
        db.word_keep(dessert, "desert", at(1)).unwrap();
        // One more identical fix, as a build before vb-hunt-w-H1 counted it.
        db.conn()
            .execute(
                "UPDATE lexicon_heard SET corrections = 2 WHERE heard = 'desert'",
                [],
            )
            .unwrap();
        db.conn()
            .execute("UPDATE lexicon_heard SET live_by = NULL", [])
            .unwrap();
        assert_eq!(db.words_check_real_pairs().unwrap(), 1);
        assert!(!replaces(&db, "desert"), "paused once (d221)");
        db.word_switch_on(dessert, "desert", at(2)).unwrap();
        assert_eq!(db.words_check_real_pairs().unwrap(), 0);
        assert!(replaces(&db, "desert"), "kept again, it stays kept");
    }

    /// d222 (orchestrator, option b): the pass pauses a rule only when its spelling is all English.
    /// A name Whisper learned from an English-sounding heard form ("or even" -> "Oriven") stays
    /// live: the user would notice their own name going wrong after an update.
    #[test]
    fn d222_a_name_learned_from_english_sounds_stays_live() {
        let (db, _tmp) = temp_db();
        old_rule(&db, "Oriven", "draft", "or even", 2, true);
        assert_eq!(db.words_check_real_pairs().unwrap(), 0);
        assert!(
            replaces(&db, "or even"),
            "or even -> Oriven stays live (d222)"
        );
    }

    /// d222: an all-English spelling Whisper learned by itself is paused ("fifteen" -> "fifty").
    #[test]
    fn d222_an_english_spelling_learned_by_itself_is_paused() {
        let (db, _tmp) = temp_db();
        old_rule(&db, "fifty", "draft", "fifteen", 2, true);
        assert_eq!(db.words_check_real_pairs().unwrap(), 1);
        assert!(
            !replaces(&db, "fifteen"),
            "fifteen -> fifty is paused (d222)"
        );
    }

    /// d222: a spelling stored with a capital letter (Grace, Mark) is a name, though each is also
    /// an English word: it stays live. The list keeps no sentence context, so any capital counts
    /// (the choice that leaves the user's working corrections alone).
    #[test]
    fn d222_a_capitalised_spelling_is_a_name_and_stays_live() {
        let (db, _tmp) = temp_db();
        old_rule(&db, "Grace", "draft", "grays", 2, true);
        old_rule(&db, "Mark", "after_paste", "mock", 3, true);
        assert_eq!(db.words_check_real_pairs().unwrap(), 0);
        assert!(replaces(&db, "grays"), "grays -> Grace stays live (d222)");
        assert!(replaces(&db, "mock"), "mock -> Mark stays live (d222)");
    }

    /// Who made a heard form live, as the list records it from now on (d221): `live_by`.
    fn live_by(db: &Db, heard: &str) -> Option<String> {
        db.conn()
            .query_row(
                "SELECT live_by FROM lexicon_heard WHERE heard = ?1",
                [heard],
                |r| r.get(0),
            )
            .unwrap()
    }

    /// d221: the list records whether Whisper or the user made each heard form live: a second
    /// identical fix is Whisper's; Keep, Keep all and a form the user typed are the user's. A
    /// form still waiting has none.
    #[test]
    fn d221_the_list_records_who_made_each_form_live() {
        let (db, _tmp) = temp_db();
        // Whisper: a second identical fix.
        db.word_learn("Torai", "Tauri", WordSource::Draft, at(0))
            .unwrap();
        assert!(matches!(
            db.word_learn("Torai", "Tauri", WordSource::Draft, at(1))
                .unwrap(),
            Learned::Activated(_)
        ));
        assert_eq!(
            live_by(&db, "Torai").as_deref(),
            Some("whisper"),
            "self-learned"
        );
        // The user: Keep on a learned form.
        let Learned::Suggested(vulkan) = db
            .word_learn("Volcan", "Vulkan", WordSource::Draft, at(2))
            .unwrap()
        else {
            panic!("Volcan -> Vulkan is suggested");
        };
        assert_eq!(live_by(&db, "Volcan"), None, "waiting forms have none");
        db.word_keep(vulkan, "Volcan", at(3)).unwrap();
        assert_eq!(live_by(&db, "Volcan").as_deref(), Some("user"), "Keep");
        // The user: Keep all on an imported word.
        db.words_import_pending(
            &[PendingWord {
                text: "sherpa-onnx".into(),
                kind: WordKind::Both,
                heard: strings(&["Sherpa Onyx"]),
            }],
            at(3),
        )
        .unwrap();
        assert_eq!(live_by(&db, "Sherpa Onyx"), None, "imported, waiting");
        let sherpa = db
            .words()
            .unwrap()
            .into_iter()
            .find(|w| w.text == "sherpa-onnx")
            .unwrap()
            .id;
        db.word_keep_all(sherpa, at(4)).unwrap();
        assert_eq!(
            live_by(&db, "Sherpa Onyx").as_deref(),
            Some("user"),
            "Keep all"
        );
        // The user: a form typed on the Words screen.
        db.word_add("Oriven", &strings(&["Orivage"]), at(4))
            .unwrap();
        assert_eq!(live_by(&db, "Orivage").as_deref(), Some("user"), "typed");
    }

    /// d221: a form the list records as the user's stays live under the d217 pass, whatever its
    /// count.
    #[test]
    fn d221_a_form_the_user_made_live_is_never_paused() {
        let (db, _tmp) = temp_db();
        old_rule(&db, "dessert", "draft", "desert", 3, true);
        db.conn()
            .execute(
                "UPDATE lexicon_heard SET live_by = 'user' WHERE heard = 'desert'",
                [],
            )
            .unwrap();
        assert_eq!(db.words_check_real_pairs().unwrap(), 0);
        assert!(replaces(&db, "desert"), "the user's stays live");
    }

    /// d225: the user turning a switched-off form back on is the user's choice (`live_by`), so a
    /// later check never switches it off again.
    #[test]
    fn d225_a_form_turned_back_on_is_the_users() {
        let (db, _tmp) = temp_db();
        let fifty = old_rule(&db, "fifty", "draft", "fifteen", 2, true);
        assert_eq!(db.words_check_real_pairs().unwrap(), 1);
        db.word_switch_on(fifty, "fifteen", at(1)).unwrap();
        assert_eq!(
            live_by(&db, "fifteen").as_deref(),
            Some("user"),
            "turned back on by the user"
        );
    }

    /// d229 (orchestrator): the d225 pass has its own once-marker. A database where a build with
    /// d168's first pass already set `words.d168_checked` still gets this pass, once.
    #[test]
    fn d229_the_pass_runs_once_where_d168_marked_its_check() {
        let (db, _tmp) = temp_db();
        old_rule(&db, "fifty", "draft", "fifteen", 2, true);
        db.conn()
            .execute(
                "INSERT INTO settings (key, value) VALUES (?1, 'x')
                 ON CONFLICT (key) DO UPDATE SET value = excluded.value",
                [D168_CHECKED_KEY],
            )
            .unwrap();
        assert_eq!(
            db.words_check_real_pairs().unwrap(),
            1,
            "d168's marker doesn't stop the d225 pass"
        );
        assert!(!replaces(&db, "fifteen"));
        assert_eq!(db.words_check_real_pairs().unwrap(), 0, "once");
    }

    /// d225: only a form Whisper made live is switched off. One still waiting for the user's Keep
    /// stays waiting, not off, whatever its count (vb-read-d225 M3: two fixes counted here, so
    /// only the waiting check keeps it out).
    #[test]
    fn d225_a_waiting_form_is_not_switched_off() {
        let (db, _tmp) = temp_db();
        let fifty = old_rule(&db, "fifty", "draft", "fifteen", 2, false);
        assert_eq!(db.words_check_real_pairs().unwrap(), 0, "nothing was live");
        let row = row_of(&db, "fifty");
        assert!(row.off.is_empty(), "a waiting form isn't switched off");
        assert_eq!(row.pending, strings(&["fifteen"]));
        assert_eq!(row.id, fifty);
    }

    /// d228 (orchestrator, a1): first names count as real words (decision 168), so Whisper never
    /// learns one name as another by itself ("Jon" and "John" can be different people), nor one
    /// number as another. The user can still add either by hand; a spelling that isn't a real
    /// word still learns.
    #[test]
    fn d228_a_name_is_never_learned_as_another_and_numbers_do_not() {
        let (db, _tmp) = temp_db();
        for (heard, text) in [("Jon", "John"), ("Sara", "Sarah"), ("15", "16")] {
            for n in 0..2 {
                assert_eq!(
                    db.word_learn(heard, text, WordSource::Draft, at(n))
                        .unwrap(),
                    Learned::Refused,
                    "{heard} -> {text}, fix {}",
                    n + 1
                );
            }
        }
        assert!(matches!(
            db.word_learn("Torai", "Tauri", WordSource::Draft, at(3))
                .unwrap(),
            Learned::Suggested(_)
        ));
    }

    /// d228 (orchestrator, b2): a number pair Whisper learned by itself ("15" -> "16") is switched
    /// off by the one pass, still listed.
    #[test]
    fn d228_a_number_pair_learned_by_itself_is_switched_off() {
        let (db, _tmp) = temp_db();
        old_rule(&db, "16", "draft", "15", 2, true);
        assert_eq!(
            db.words_check_real_pairs().unwrap(),
            1,
            "15 -> 16 is switched off"
        );
        assert!(!replaces(&db, "15"));
        assert_eq!(row_of(&db, "16").off, strings(&["15"]));
    }

    /// vb-d228-L1: only a number PAIR is switched off. A number learned from a heard form that isn't
    /// a real word ("twenny" -> "20") is one today's rule still learns, so it stays live.
    #[test]
    fn d228_a_number_learned_from_a_non_word_stays_live() {
        let (db, _tmp) = temp_db();
        old_rule(&db, "20", "draft", "twenny", 2, true);
        assert_eq!(db.words_check_real_pairs().unwrap(), 0);
        assert!(replaces(&db, "twenny"), "twenny -> 20 stays live");
    }

    /// d228 (b2): a name Whisper learned by itself as another name ("Ian" -> "Amy", "Jon" ->
    /// "John"), which today's rule refuses, is switched off. A learned spelling of one name stays
    /// live: from a heard form that isn't a real word ("Orivne" -> "Oriven") or from English
    /// sounds ("grays" -> "Grace", d222).
    #[test]
    fn d228_a_name_learned_as_another_name_is_switched_off() {
        let (db, _tmp) = temp_db();
        old_rule(&db, "Amy", "draft", "Ian", 2, true);
        old_rule(&db, "John", "after_paste", "Jon", 3, true);
        old_rule(&db, "Oriven", "draft", "Orivne", 2, true);
        old_rule(&db, "Grace", "draft", "grays", 2, true);
        assert_eq!(
            db.words_check_real_pairs().unwrap(),
            2,
            "Ian -> Amy and Jon -> John are switched off"
        );
        assert!(!replaces(&db, "Ian"));
        assert!(!replaces(&db, "Jon"));
        assert!(
            replaces(&db, "Orivne"),
            "a learned spelling of one name stays live"
        );
        assert!(replaces(&db, "grays"), "grays -> Grace stays live (d222)");
    }

    /// vb-hunt-w-M1: two identical fixes of one short name to another ("Ian" -> "Amy") made it
    /// live, and every later "Ian" was written "Amy". Short names that are other names teach
    /// nothing now; nor does "Sara" -> "Sarah": both are first names (d228).
    #[test]
    fn a_short_name_is_never_learned_as_another() {
        let (db, _tmp) = temp_db();
        for (heard, text) in [("Ian", "Amy"), ("Jon", "Ron"), ("Sarah", "Susan")] {
            for n in 0..2 {
                assert_eq!(
                    db.word_learn(heard, text, WordSource::Draft, at(n))
                        .unwrap(),
                    Learned::Refused,
                    "{heard} -> {text}, fix {}",
                    n + 1
                );
            }
        }
        // vc-wM1-core-L1: those are listed names, which d228 refuses first. A new word off the name
        // list leaves only `close`'s short-name rule: one sound off ("Jor"), or the same sounds with
        // another vowel ("Rin"), is another name.
        for (heard, text) in [("Jon", "Jor"), ("Ron", "Rin")] {
            assert!(!whisper_ai::words::all_real(text), "{text} is unlisted");
            assert_eq!(
                db.word_learn(heard, text, WordSource::Draft, at(2))
                    .unwrap(),
                Learned::Refused,
                "{heard} -> {text}, only the short-name rule refuses it"
            );
        }
        assert!(db.words().unwrap().is_empty(), "nothing suggested or live");
        assert_eq!(
            db.word_learn("Sara", "Sarah", WordSource::Draft, at(3))
                .unwrap(),
            Learned::Refused,
            "Sara -> Sarah: both are first names (d228)"
        );
    }

    /// CoS ruling on VB t10-3 W5-M1 (residual): short names that sound alike pass `close`, so a fix
    /// whose old word is itself in the list (one of the user's names or terms) teaches nothing.
    #[test]
    fn a_listed_word_is_never_learned_as_a_mishearing() {
        let (db, _tmp) = temp_db();
        for name in [
            "Oriven", "Erin", "Dan", "Dozh", "Julie", "Jamie", "Tom", "Tim",
        ] {
            db.word_add(name, &[], at(0)).unwrap();
        }
        for (heard, text) in [
            ("Erin", "Oriven"),
            ("Dan", "Dozh"),
            ("Julie", "Jamie"),
            ("tom", "Tim"),
        ] {
            assert_eq!(
                db.word_learn(heard, text, WordSource::Draft, at(1))
                    .unwrap(),
                Learned::Refused,
                "{heard} -> {text}"
            );
        }
        assert!(db.words().unwrap().iter().all(|w| w.heard.is_empty()));
        // An unlisted mishearing of a listed word still teaches.
        assert!(matches!(
            db.word_learn("Orivage", "Oriven", WordSource::Draft, at(2))
                .unwrap(),
            Learned::Suggested(_)
        ));
    }

    /// VB t10-3 M3: the Words screen sends `row.heard` back when it pins; a pending slip stays
    /// pending.
    #[test]
    fn saving_a_word_keeps_its_pending_heard_forms_pending() {
        let (db, _tmp) = temp_db();
        let id = db
            .word_add("Oriven", &strings(&["Orivage"]), at(0))
            .unwrap();
        db.word_learn("Erin", "Oriven", WordSource::Draft, at(1))
            .unwrap();
        let row = db.word(id).unwrap().unwrap();
        db.word_update(id, "Oriven", &row.heard, true, at(2))
            .unwrap();
        let w = db.word(id).unwrap().unwrap();
        assert!(w.pinned);
        assert_eq!(w.pending, strings(&["Erin"]));
        assert_eq!(db.words_active().unwrap()[0].heard, strings(&["Orivage"]));
        // A form the user adds on the screen is live at once.
        db.word_update(
            id,
            "Oriven",
            &strings(&["Orivage", "Erin", "Orive"]),
            true,
            at(3),
        )
        .unwrap();
        assert_eq!(
            db.words_active().unwrap()[0].heard,
            strings(&["Orivage", "Orive"])
        );
    }

    /// VC's vc-hunt-M18: the Words page sends the heard forms it read when it pins or edits; a
    /// form learned after it read them stays, pending as it was.
    #[test]
    fn a_form_learned_after_the_page_read_survives_a_pin() {
        let (db, _tmp) = temp_db();
        let id = db
            .word_add("Oriven", &strings(&["Orivage"]), at(0))
            .unwrap();
        let read = db.word(id).unwrap().unwrap().heard;
        db.word_learn("Erin", "Oriven", WordSource::Draft, at(1))
            .unwrap();
        db.word_edit(id, "Oriven", &read, Some(read.as_slice()), true, at(2))
            .unwrap();
        let w = db.word(id).unwrap().unwrap();
        assert!(w.pinned);
        assert_eq!(w.heard, strings(&["Orivage", "Erin"]));
        assert_eq!(w.pending, strings(&["Erin"]));
        // A form the page read and the user took out still goes.
        db.word_edit(id, "Oriven", &[], Some(read.as_slice()), true, at(3))
            .unwrap();
        assert_eq!(db.word(id).unwrap().unwrap().heard, strings(&["Erin"]));
    }

    /// VC's vc-hunt-L24: the transcript's words are compared without the punctuation at their
    /// edges or a trailing "'s", so a heard form typed with them never matched, and dropping them
    /// could turn "C++" into "C". A new one is refused; punctuation inside a word is fine.
    #[test]
    fn heard_forms_with_edge_punctuation_are_refused() {
        let (db, _tmp) = temp_db();
        for bad in ["Tori.", "Tori's", "C++", "Mr. Smith", "(Tori)"] {
            let added = db.word_add("Tauri", &strings(&[bad]), at(0));
            assert!(added.is_err(), "{bad}");
        }
        let id = db
            .word_add("Tauri", &strings(&["Tori", "Tor-ai", "O'Tori"]), at(0))
            .unwrap();
        db.word_add("C++", &strings(&["see plus plus"]), at(0))
            .unwrap();
        // A form stored before the rule doesn't stop a Pin.
        db.conn()
            .execute(
                "INSERT INTO lexicon_heard (entry, heard, corrections, created)
                 VALUES (?1, 'Torai.', 0, 'then')",
                [id],
            )
            .unwrap();
        let mut heard = db.word(id).unwrap().unwrap().heard;
        db.word_edit(id, "Tauri", &heard, Some(heard.as_slice()), true, at(1))
            .unwrap();
        heard.push("Tow ray".into());
        db.word_update(id, "Tauri", &heard, true, at(2)).unwrap();
        assert_eq!(row_of(&db, "Tauri").heard.len(), 5);
    }

    /// VC's vc-hunt-L25: SQLite's NOCASE folds only A-Z, so words or heard forms differing only
    /// in a non-English letter's case could both be stored, and then neither replaced anything.
    #[test]
    fn case_twins_outside_a_to_z_are_one_word() {
        let (db, _tmp) = temp_db();
        db.word_add("Émile", &[], at(0)).unwrap();
        assert!(db.word_add("émile", &[], at(1)).is_err());
        let zoe = db.word_add("Zoë", &strings(&["zoé"]), at(0)).unwrap();
        assert!(db.word_add("Chloë", &strings(&["zoÉ"]), at(1)).is_err());
        let lex = Lexicon {
            entries: db.words_active().unwrap(),
            ..Lexicon::default()
        };
        assert_eq!(replace("ask zoé", &lex).text, "ask Zoë");
        // On one word, a case-only change of a heard form renames it, never a twin.
        db.word_update(zoe, "Zoë", &strings(&["ZOÉ"]), false, at(2))
            .unwrap();
        assert_eq!(row_of(&db, "Zoë").heard, strings(&["ZOÉ"]));
    }

    /// VB t10-3 L9: a word that faded back to suggested comes back when a live heard form of it
    /// is corrected again.
    #[test]
    fn a_faded_word_comes_back_through_a_correction() {
        let (db, _tmp) = temp_db();
        let id = db
            .word_add("Oriven", &strings(&["Orivage"]), at(0))
            .unwrap();
        assert_eq!(db.words_fade(at(100)).unwrap(), 1);
        assert_eq!(
            db.word_learn("Orivage", "Oriven", WordSource::Draft, at(101))
                .unwrap(),
            Learned::Activated(id)
        );
        assert_eq!(db.word(id).unwrap().unwrap().state, WordState::Active);
    }

    #[test]
    fn keep_makes_a_heard_form_live_and_undo_removes_a_new_word() {
        let (db, _tmp) = temp_db();
        let Learned::Suggested(id) = db
            .word_learn("Torai", "Tauri", WordSource::Draft, at(0))
            .unwrap()
        else {
            panic!("not suggested")
        };
        assert!(db.words_active().unwrap().is_empty());
        db.word_keep(id, "torai", at(1)).unwrap();
        assert_eq!(
            db.words_active().unwrap(),
            vec![Entry {
                id,
                text: "Tauri".into(),
                heard: strings(&["Torai"]),
            }]
        );
        let Learned::Suggested(other) = db
            .word_learn("Volcan", "Vulkan", WordSource::Draft, at(2))
            .unwrap()
        else {
            panic!("not suggested")
        };
        db.word_undo(other, "Volcan").unwrap();
        assert_eq!(db.word(other).unwrap().unwrap().state, WordState::Removed);
        assert_eq!(
            db.word_learn("Volcan", "Vulkan", WordSource::Draft, at(3))
                .unwrap(),
            Learned::Refused
        );
        assert!(db.word_keep(9999, "x", at(4)).is_err());
        assert!(db.word_undo(9999, "x").is_err());
    }

    #[test]
    fn common_words_case_edits_and_undone_words_are_never_learned() {
        let (db, _tmp) = temp_db();
        for (heard, text) in [
            ("flo", "flow"),                 // a common word
            ("Wisper flow", "Whisper Flow"), // every word common
            ("even", "Oriven"),              // a one-word heard form that is common
            ("oriven", "Oriven"),            // case only
            ("", "Oriven"),
        ] {
            assert_eq!(
                db.word_learn(heard, text, WordSource::Draft, at(0))
                    .unwrap(),
                Learned::Refused,
                "{heard} -> {text}"
            );
        }
        assert!(db.words().unwrap().is_empty());
        // Nor from common words at all, even as a phrase (CoS ruling on VB t10-3 W5-M1): "Whisper
        // Flow" -> "Wispr Flow" is the user's to add by hand.
        assert_eq!(
            db.word_learn("whisper flow", "Wispr Flow", WordSource::Draft, at(0))
                .unwrap(),
            Learned::Refused
        );
        // Undo removes a learned word, and the same correction never brings it back on its own.
        let Learned::Suggested(id) = db
            .word_learn("Torai", "Tauri", WordSource::Draft, at(0))
            .unwrap()
        else {
            panic!("not suggested")
        };
        db.word_set_state(id, WordState::Removed, at(1)).unwrap();
        assert_eq!(
            db.word_learn("Torai", "Tauri", WordSource::Draft, at(2))
                .unwrap(),
            Learned::Refused
        );
        assert_eq!(db.word(id).unwrap().unwrap().state, WordState::Removed);
        // A heard form another word owns isn't taken over.
        db.word_add("Tauri app", &strings(&["Torii"]), at(3))
            .unwrap();
        assert_eq!(
            db.word_learn("Torii", "Torri", WordSource::Draft, at(3))
                .unwrap(),
            Learned::Refused
        );
        // The user can still add an undone word by hand; it comes back active.
        assert_eq!(db.word_add("Tauri", &[], at(4)).unwrap(), id);
        assert_eq!(db.word(id).unwrap().unwrap().state, WordState::Active);
    }

    #[test]
    fn unused_words_fade_back_to_suggested_after_90_days() {
        let (db, _tmp) = temp_db();
        let used = db.word_add("Tauri", &[], at(0)).unwrap();
        let idle = db.word_add("Vulkan", &[], at(0)).unwrap();
        let pinned = db.word_add("Oriven", &[], at(0)).unwrap();
        db.word_update(pinned, "Oriven", &[], true, at(0)).unwrap();
        db.word_used(used, at(20)).unwrap();
        assert_eq!(
            db.words_fade(at(90)).unwrap(),
            0,
            "exactly 90 days isn't over"
        );
        assert_eq!(db.words_fade(at(91)).unwrap(), 1);
        let state = |id| db.word(id).unwrap().unwrap().state;
        assert_eq!(state(idle), WordState::Suggested);
        assert_eq!(state(used), WordState::Active);
        assert_eq!(state(pinned), WordState::Active);
        assert_eq!(db.words_fade(at(111)).unwrap(), 1, "20 + 91 days");
        assert_eq!(state(used), WordState::Suggested);
        assert_eq!(state(pinned), WordState::Active);
        // Nothing is deleted, and Keep brings a faded word back for another 90 days.
        assert_eq!(db.words().unwrap().len(), 3);
        db.word_set_state(idle, WordState::Active, at(200)).unwrap();
        assert_eq!(db.words_fade(at(289)).unwrap(), 0);
        assert_eq!(state(idle), WordState::Active);
    }

    #[test]
    fn only_active_words_feed_the_replacement_layer() {
        let (db, _tmp) = temp_db();
        let tauri = db.word_add("Tauri", &strings(&["Torai"]), at(0)).unwrap();
        let Learned::Suggested(_) = db
            .word_learn("Orivage", "Oriven", WordSource::Draft, at(0))
            .unwrap()
        else {
            panic!("not suggested")
        };
        let gone = db.word_add("Vulkan", &[], at(0)).unwrap();
        db.word_set_state(gone, WordState::Removed, at(0)).unwrap();
        assert_eq!(
            db.words_active().unwrap(),
            vec![Entry {
                id: tauri,
                text: "Tauri".into(),
                heard: strings(&["Torai"]),
            }]
        );
    }

    /// t10 W3: pinned words first, then the most used, then the most recent; only active ones.
    #[test]
    fn hotwords_are_the_top_active_words() {
        let (db, _tmp) = temp_db();
        let tauri = db.word_add("Tauri", &[], at(0)).unwrap();
        let vulkan = db.word_add("Vulkan", &[], at(1)).unwrap();
        let pinned = db.word_add("Oriven", &[], at(0)).unwrap();
        db.word_update(pinned, "Oriven", &[], true, at(0)).unwrap();
        db.word_add("sherpa-onnx", &[], at(2)).unwrap();
        db.word_used(tauri, at(3)).unwrap();
        db.word_used(tauri, at(4)).unwrap();
        db.word_used(vulkan, at(5)).unwrap();
        let gone = db.word_add("Diarization", &[], at(6)).unwrap();
        db.word_set_state(gone, WordState::Removed, at(6)).unwrap();
        db.word_learn("Torai", "Toray", WordSource::Draft, at(7))
            .unwrap();
        assert_eq!(
            db.hotwords(10).unwrap(),
            strings(&["Oriven", "Tauri", "Vulkan", "sherpa-onnx"])
        );
        assert_eq!(db.hotwords(2).unwrap(), strings(&["Oriven", "Tauri"]));
    }

    /// d279: deleting a word takes the pre-update copy of the database with it.
    #[test]
    fn deleting_a_word_removes_the_database_copy() {
        let (db, tmp) = temp_db();
        let id = db.word_add("Tauri", &strings(&["Torai"]), at(0)).unwrap();
        let copy = crate::store::migrations::backup_of(&tmp.path().join("data").join("whisper.db"));
        std::fs::write(&copy, "old rows").unwrap();
        db.word_delete(id).unwrap();
        assert!(!copy.exists());
    }

    /// d279: a heard form taken out in the word's editor is a delete too.
    #[test]
    fn taking_a_heard_form_out_removes_the_database_copy() {
        let (db, tmp) = temp_db();
        let id = db
            .word_add("Tauri", &strings(&["Torai", "Towry"]), at(0))
            .unwrap();
        let copy = crate::store::migrations::backup_of(&tmp.path().join("data").join("whisper.db"));
        std::fs::write(&copy, "old rows").unwrap();
        db.word_update(
            id,
            "Tauri",
            &strings(&["Torai", "Towry", "Tawri"]),
            false,
            at(1),
        )
        .unwrap();
        assert!(copy.exists(), "adding a form deletes nothing");
        db.word_update(id, "Tauri", &strings(&["Torai"]), false, at(2))
            .unwrap();
        assert!(!copy.exists());
    }

    /// d279: the word chip's drop takes the pre-update copy with it, and refuses when it can't.
    #[test]
    fn dropping_a_heard_form_removes_the_database_copy_or_drops_nothing() {
        let (db, tmp) = temp_db();
        db.words_import_pending(&parse_pending(SEED).unwrap(), at(0))
            .unwrap();
        let k = db
            .words()
            .unwrap()
            .into_iter()
            .find(|w| w.text == "Oriven")
            .unwrap()
            .id;
        let copy = crate::store::migrations::backup_of(&tmp.path().join("data").join("whisper.db"));
        std::fs::create_dir_all(copy.join("x")).unwrap();
        let before = db.word(k).unwrap().unwrap().pending;
        let err = db.word_drop_pending(k, "orovage").unwrap_err().to_string();
        assert!(err.contains("nothing was deleted"), "{err}");
        assert_eq!(db.word(k).unwrap().unwrap().pending, before);
        std::fs::remove_dir_all(&copy).unwrap();
        std::fs::write(&copy, "old rows").unwrap();
        db.word_drop_pending(k, "orovage").unwrap();
        assert!(!copy.exists());
    }

    /// d279: Learned-undo takes the pre-update copy with it, and refuses when it can't.
    #[test]
    fn undoing_a_learned_form_removes_the_database_copy_or_changes_nothing() {
        let (db, tmp) = temp_db();
        let Learned::Suggested(id) = db
            .word_learn("Orivage", "Oriven", WordSource::Draft, at(0))
            .unwrap()
        else {
            panic!("not suggested")
        };
        let copy = crate::store::migrations::backup_of(&tmp.path().join("data").join("whisper.db"));
        std::fs::create_dir_all(copy.join("x")).unwrap();
        let err = db.word_undo(id, "Orivage").unwrap_err().to_string();
        assert!(err.contains("nothing was deleted"), "{err}");
        assert_eq!(db.word(id).unwrap().unwrap().state, WordState::Suggested);
        std::fs::remove_dir_all(&copy).unwrap();
        std::fs::write(&copy, "old rows").unwrap();
        db.word_undo(id, "Orivage").unwrap();
        assert!(!copy.exists());
    }

    #[test]
    fn use_counts_and_delete() {
        let (db, _tmp) = temp_db();
        let id = db.word_add("Tauri", &strings(&["Torai"]), at(0)).unwrap();
        db.word_used(id, at(1)).unwrap();
        db.word_used(id, at(2)).unwrap();
        let w = db.word(id).unwrap().unwrap();
        assert_eq!((w.hits, w.last_used), (2, Some(ts(&at(2)))));
        db.word_delete(id).unwrap();
        assert_eq!(db.word(id).unwrap(), None);
        // Its heard forms went with it.
        db.word_add("Torii", &strings(&["Torai"]), at(3)).unwrap();
    }

    #[test]
    fn custom_words_are_imported_once() {
        let (db, _tmp) = temp_db();
        db.word_add("Tauri", &[], at(0)).unwrap();
        let custom = strings(&["cjpais", "  ", "Whisper", "tauri", "CJPAIS", "a b c d e f"]);
        assert_eq!(db.words_import(&custom, at(1)).unwrap(), 2);
        let texts: Vec<(String, WordSource, WordState)> = db
            .words()
            .unwrap()
            .into_iter()
            .map(|w| (w.text, w.source, w.state))
            .collect();
        assert_eq!(
            texts,
            vec![
                ("cjpais".into(), WordSource::Import, WordState::Active),
                ("Tauri".into(), WordSource::Manual, WordState::Active),
                ("Whisper".into(), WordSource::Import, WordState::Active),
            ]
        );
        assert_eq!(db.words_import(&strings(&["Vulkan"]), at(2)).unwrap(), 0);
        assert_eq!(db.words().unwrap().len(), 3);
    }

    fn row_of(db: &Db, text: &str) -> WordRow {
        db.words()
            .unwrap()
            .into_iter()
            .find(|w| w.text == text)
            .unwrap_or_else(|| panic!("{text} isn't listed"))
    }

    fn reopen(tmp: &tempfile::TempDir) -> Db {
        Db::open(&tmp.path().join("data"), &tmp.path().join("docs")).unwrap()
    }

    /// Decision 168 (VB's w-H1 and w-M1): Whisper never learns a correction by itself when both
    /// sides are real words; numbers and common first names count as real words.
    #[test]
    fn two_real_words_are_never_learned() {
        let (db, _tmp) = temp_db();
        for (heard, text) in [
            ("fifteen", "fifty"),
            ("effect", "affect"),
            ("Ian", "Amy"),
            ("Tim", "Tom"),
            ("Fifteen chairs", "Fifty chairs"),
            ("15", "50"),
        ] {
            for day in 0..3 {
                assert_eq!(
                    db.word_learn(heard, text, WordSource::Draft, at(day))
                        .unwrap(),
                    Learned::Refused,
                    "{heard} -> {text}, day {day}"
                );
            }
        }
        assert!(db.words().unwrap().is_empty());
        // Decision 169: "Tori" is a first name, but "Tauri" isn't a real word, so it still learns.
        assert!(words::is_real_word("Tori"));
        assert!(!words::is_real_word("Tauri"));
        let Learned::Suggested(id) = db
            .word_learn("Tori", "Tauri", WordSource::Draft, at(3))
            .unwrap()
        else {
            panic!("not suggested")
        };
        assert_eq!(
            db.word_learn("Tori", "Tauri", WordSource::AfterPaste, at(4))
                .unwrap(),
            Learned::Activated(id)
        );
        assert_eq!(
            db.words_active().unwrap(),
            vec![Entry {
                id,
                text: "Tauri".into(),
                heard: strings(&["Tori"]),
            }]
        );
    }

    /// Decision 168: a replacement the user types in by hand always works, whatever the words are,
    /// and a later start leaves it alone.
    #[test]
    fn a_hand_added_real_word_pair_works() {
        let (db, tmp) = temp_db();
        let id = db.word_add("fifty", &strings(&["fifteen"]), at(0)).unwrap();
        let want = vec![Entry {
            id,
            text: "fifty".into(),
            heard: strings(&["fifteen"]),
        }];
        assert_eq!(db.words_active().unwrap(), want);
        let lexicon = Lexicon {
            entries: want.clone(),
            ..Lexicon::default()
        };
        assert_eq!(
            replace("We need fifteen chairs.", &lexicon).text,
            "We need fifty chairs."
        );
        drop(db);
        let db = reopen(&tmp);
        assert_eq!(db.words_active().unwrap(), want);
        assert!(row_of(&db, "fifty").off.is_empty());
    }

    /// Decision 168: corrections learned before the rule whose two sides are both real words stop
    /// applying at the next start and stay listed as switched off; the user can turn one back on,
    /// and it stays on. Nothing typed by hand changes.
    #[test]
    fn learned_real_word_pairs_are_switched_off_once() {
        let (db, tmp) = temp_db();
        // Rows as an older Whisper left them: learned (corrections > 0, live or pending), and one
        // typed by hand (no corrections). An older database has no check done yet.
        {
            let conn = db.conn();
            conn.execute("DELETE FROM settings WHERE key = ?1", [D225_CHECKED_KEY])
                .unwrap();
            for (text, source, heard, corrections) in [
                ("fifty", "draft", "fifteen", 2),
                ("effect", "after_paste", "affect", 1),
                ("Tauri", "draft", "Tori", 2),
                ("Amy", "manual", "Ian", 0),
            ] {
                conn.execute(
                    "INSERT INTO lexicon (text, source, state, created)
                     VALUES (?1, ?2, 'active', ?3)",
                    params![text, source, ts(&at(0))],
                )
                .unwrap();
                let id = conn.last_insert_rowid();
                conn.execute(
                    "INSERT INTO lexicon_heard (entry, heard, corrections, pending, created)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![id, heard, corrections, corrections == 1, ts(&at(0))],
                )
                .unwrap();
            }
        }
        // d225: the check runs once at start, on its own thread (not in `Db::open`).
        assert_eq!(
            db.words_check_real_pairs().unwrap(),
            1,
            "only fifteen -> fifty"
        );
        drop(db);
        let db = reopen(&tmp);
        // Switched off, still listed.
        let fifty = row_of(&db, "fifty");
        assert_eq!(fifty.heard, strings(&["fifteen"]));
        assert_eq!(fifty.off, strings(&["fifteen"]));
        // d225: effect -> affect waits for the user's Keep (one fix): it isn't switched off.
        let effect = row_of(&db, "effect");
        assert!(effect.off.is_empty());
        assert_eq!(effect.pending, strings(&["affect"]));
        // Tauri isn't a real word; Ian -> Amy was typed by hand.
        assert!(row_of(&db, "Tauri").off.is_empty());
        assert!(row_of(&db, "Amy").off.is_empty());
        // It no longer replaces, nor boosts the recogniser; the others still do.
        let active = db.words_active().unwrap();
        let heard_of = |t: &str| {
            active
                .iter()
                .find(|e| e.text == t)
                .map(|e| e.heard.clone())
                .unwrap_or_default()
        };
        assert!(heard_of("fifty").is_empty());
        assert_eq!(heard_of("Tauri"), strings(&["Tori"]));
        assert_eq!(heard_of("Amy"), strings(&["Ian"]));
        let lexicon = Lexicon {
            entries: active.clone(),
            ..Lexicon::default()
        };
        assert_eq!(
            replace("We need fifteen chairs.", &lexicon).text,
            "We need fifteen chairs."
        );
        let hot = db.hotwords(50).unwrap();
        let boosts = |w: &str| hot.iter().any(|h| h == w);
        assert!(!boosts("fifty"), "{hot:?}");
        assert!(boosts("Tauri") && boosts("Amy"), "{hot:?}");
        // Only a switched-off form of that word can be turned on (Tori is on), and not on a
        // removed word.
        let fifty = row_of(&db, "fifty").id;
        assert!(db.word_switch_on(fifty, "fifty", at(1)).is_err());
        let tauri = row_of(&db, "Tauri").id;
        assert!(db.word_switch_on(tauri, "Tori", at(1)).is_err());
        let eff = row_of(&db, "effect").id;
        db.word_set_state(eff, WordState::Removed, at(1)).unwrap();
        assert!(db.word_switch_on(eff, "affect", at(1)).is_err());
        // The user turns fifteen -> fifty back on: it replaces again, and the next start keeps it.
        db.word_switch_on(fifty, "FIFTEEN", at(2)).unwrap();
        drop(db);
        let db = reopen(&tmp);
        let row = row_of(&db, "fifty");
        assert_eq!(row.state, WordState::Active);
        assert!(row.off.is_empty() && row.pending.is_empty());
        let lexicon = Lexicon {
            entries: db.words_active().unwrap(),
            ..Lexicon::default()
        };
        assert_eq!(
            replace("We need fifteen chairs.", &lexicon).text,
            "We need fifty chairs."
        );
        assert_eq!(db.words_check_real_pairs().unwrap(), 0, "once only");
    }

    /// VB's w-M2: Undo on a new slip of a word that faded back to suggested drops only that slip;
    /// its live heard forms keep working.
    #[test]
    fn undo_on_a_faded_word_drops_only_the_slip() {
        let (db, _tmp) = temp_db();
        let id = db
            .word_add("Oriven", &strings(&["Orivage"]), at(0))
            .unwrap();
        assert_eq!(db.words_fade(at(100)).unwrap(), 1);
        assert_eq!(
            db.word_learn("Erin", "Oriven", WordSource::Draft, at(101))
                .unwrap(),
            Learned::Suggested(id)
        );
        db.word_undo(id, "erin").unwrap();
        let w = db.word(id).unwrap().unwrap();
        assert_eq!(
            (w.state, w.heard, w.pending),
            (WordState::Suggested, strings(&["Orivage"]), vec![])
        );
        assert_eq!(
            db.word_learn("Orivage", "Oriven", WordSource::Draft, at(102))
                .unwrap(),
            Learned::Activated(id)
        );
    }

    /// VB's w-M3: a word said and spelled right counts as used, a hotword-only one too, so it
    /// doesn't fade at 90 days.
    #[test]
    fn words_said_right_do_not_fade() {
        let (db, _tmp) = temp_db();
        let hot = db.word_add("Diarization", &[], at(0)).unwrap();
        db.conn()
            .execute("UPDATE lexicon SET kind = 'hotword' WHERE id = ?1", [hot])
            .unwrap();
        let both = db.word_add("Tauri", &strings(&["Tori"]), at(0)).unwrap();
        let idle = db.word_add("Vulkan", &[], at(0)).unwrap();
        assert_eq!(
            db.words_spoken_only().unwrap(),
            vec![Entry {
                id: hot,
                text: "Diarization".into(),
                heard: vec![],
            }]
        );
        let lexicon = Lexicon {
            entries: db.words_active().unwrap(),
            by_sound: false,
            seen: db.words_spoken_only().unwrap(),
        };
        let r = replace("The Tauri app runs diarization.", &lexicon);
        assert_eq!(r.text, "The Tauri app runs diarization.");
        for id in &r.used {
            db.word_used(*id, at(60)).unwrap();
        }
        assert_eq!(db.words_fade(at(120)).unwrap(), 1);
        let state = |id| db.word(id).unwrap().unwrap().state;
        assert_eq!(
            (state(hot), state(both), state(idle)),
            (WordState::Active, WordState::Active, WordState::Suggested)
        );
    }

    /// VC's vc-hunt-M18: after "Never learn", a page or card read before it still offers Keep.
    /// Keep refuses the removed word; only Learn again (`word_set_state`) brings it back.
    #[test]
    fn keep_refuses_a_never_learned_word() {
        let (db, _tmp) = temp_db();
        db.word_learn("Orivage", "Oriven", WordSource::Draft, at(0))
            .unwrap();
        let id = db.words().unwrap()[0].id;
        db.word_undo(id, "Orivage").unwrap();
        let undone = db.word(id).unwrap().unwrap();
        assert_eq!(undone.state, WordState::Removed);
        assert!(db.word_keep(id, "Orivage", at(1)).is_err());
        assert!(db.word_keep(id, "", at(2)).is_err());
        let w = db.word(id).unwrap().unwrap();
        assert_eq!((w.state, w.pending), (WordState::Removed, undone.pending));
        db.word_set_state(id, WordState::Active, at(3)).unwrap();
        assert_eq!(db.word(id).unwrap().unwrap().state, WordState::Active);
    }

    /// The Words page's plain Keep: no heard form, so the word goes active and its forms stay as
    /// they are.
    #[test]
    fn keep_with_no_heard_form_keeps_the_word_alone() {
        let (db, _tmp) = temp_db();
        db.word_learn("Orivage", "Oriven", WordSource::Draft, at(0))
            .unwrap();
        let id = db.words().unwrap()[0].id;
        db.word_keep(id, "", at(1)).unwrap();
        let w = db.word(id).unwrap().unwrap();
        assert_eq!(w.state, WordState::Active);
        assert_eq!(w.pending, strings(&["Orivage"]));
    }
}
