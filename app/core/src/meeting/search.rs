//! Text search over stored meetings, for the command bar: titles, summaries, the user's notes and
//! transcripts. What is looked for, and what is found, is never logged.

use super::{files, Meetings};
use crate::ipc::meeting::{TextField, TextHit};
use std::path::Path;

/// The most hits one field returns.
const MOST_PER_FIELD: usize = 8;
/// The most characters looked for; the rest is cut.
const LONGEST_QUERY: usize = 200;
/// Characters a snippet keeps before and after what was found.
const BEFORE: usize = 30;
const AFTER: usize = 60;

const FIELDS: [TextField; 4] = [
    TextField::Title,
    TextField::Summary,
    TextField::Notes,
    TextField::Transcript,
];

impl Meetings {
    /// Meetings holding `query`, newest first: at most `limit` hits per field, and never more than
    /// `MOST_PER_FIELD`. Reads only, and takes no lock a save holds.
    pub fn text_search(&self, query: &str, limit: u32) -> anyhow::Result<Vec<TextHit>> {
        // As typed, its spaces made single: a leading "#" or "-" is part of what is looked for.
        let query = query.split_whitespace().collect::<Vec<_>>().join(" ");
        let query: String = query.chars().take(LONGEST_QUERY).collect();
        let limit = (limit as usize).min(MOST_PER_FIELD);
        if query.is_empty() || limit == 0 {
            return Ok(Vec::new());
        }
        let needle = lower(&query);
        let mut said = self.db.transcript_matches(&query, limit)?;
        let dir = files::meetings_dir(&self.cfg.docs_dir);
        let mut found = [0; FIELDS.len()];
        let mut hits = Vec::new();
        for m in self.db.list()? {
            if found.iter().all(|n| *n >= limit) {
                break;
            }
            let folder = dir.join(&m.dir);
            for (i, field) in FIELDS.into_iter().enumerate() {
                if found[i] >= limit {
                    continue;
                }
                let text = match field {
                    TextField::Title => m.row.title.clone(),
                    TextField::Summary => stored(&folder.join(files::SUMMARY), m.row.id),
                    TextField::Notes => stored(&folder.join(files::NOTES), m.row.id),
                    TextField::Transcript => said.remove(&m.row.id).unwrap_or_default(),
                };
                if let Some(snippet) = snippet(&text, &needle) {
                    found[i] += 1;
                    hits.push(TextHit {
                        meeting_id: m.row.id,
                        title: m.row.title.clone(),
                        started_at: m.row.started_at.clone(),
                        field,
                        snippet,
                    });
                }
            }
        }
        Ok(hits)
    }
}

/// One meeting's file; one that can't be read is skipped, not a failed search.
fn stored(path: &Path, id: i64) -> String {
    files::read_or_empty(path).unwrap_or_else(|_| {
        log::debug!("meeting {id}: a file couldn't be searched");
        String::new()
    })
}

/// `text` as one line, without the Markdown that opens a line or marks bold.
fn one_line(text: &str) -> String {
    let words: Vec<&str> = text
        .lines()
        .map(|l| l.trim_start_matches(|c: char| c.is_whitespace() || "#-*>".contains(c)))
        .flat_map(str::split_whitespace)
        .collect();
    words.join(" ").replace("**", "")
}

/// One lower-case character for each of `text`'s, so places found line up with it.
fn lower(text: &str) -> Vec<char> {
    text.chars()
        .map(|c| c.to_lowercase().next().unwrap_or(c))
        .collect()
}

/// The words around the first place `text` holds `needle` (lower case, not empty).
fn snippet(text: &str, needle: &[char]) -> Option<String> {
    let clean = one_line(text);
    let low = lower(&clean);
    let at = low.windows(needle.len()).position(|w| w == needle)?;
    let from = at.saturating_sub(BEFORE);
    let to = (at + needle.len() + AFTER).min(low.len());
    let cut: String = clean.chars().skip(from).take(to - from).collect();
    let (before, after) = (
        if from > 0 { "\u{2026}" } else { "" },
        if to < low.len() { "\u{2026}" } else { "" },
    );
    Some(format!("{before}{}{after}", cut.trim()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_snippet_is_one_clean_line_around_the_match_in_any_case() {
        let needle = lower("\u{c9}LODIE");
        assert_eq!(
            snippet("## Notes\n\n- Ask **\u{e9}lodie** about it", &needle).as_deref(),
            Some("Notes Ask \u{e9}lodie about it")
        );
        assert_eq!(snippet("nobody here", &needle), None);
    }

    #[test]
    fn a_long_text_is_cut_on_characters_with_a_mark_at_each_cut() {
        let text = format!("{}target{}", "\u{e9}".repeat(100), "\u{fc}".repeat(100));
        let cut = snippet(&text, &lower("target")).unwrap();
        assert_eq!(
            cut,
            format!(
                "\u{2026}{}target{}\u{2026}",
                "\u{e9}".repeat(BEFORE),
                "\u{fc}".repeat(AFTER)
            )
        );
    }
}
