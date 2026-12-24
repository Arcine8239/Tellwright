//! d264 chat: the tables in an agent answer and the CSV the user saves from one. The core finds the
//! table again in the stored answer when the user saves it (the UI never sends file text), and
//! writes it as RFC 4180 CSV with a guard against formulas: a cell Excel would read as a formula
//! (it starts with `=`, `+`, `-`, `@`, a tab or a carriage return) is made text with a leading `'`,
//! except a plain number (`-5`, `+3.2`), which stays a number.

use std::sync::LazyLock;

use regex::Regex;

/// One Markdown pipe table of an answer: its rows, the header first, every row as wide as the widest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Table {
    pub rows: Vec<Vec<String>>,
}

/// The pipe tables of `answer`, in the order they appear (table number 0 is the first). The UI numbers
/// them with `parseAnswer` (`pipeTable.ts`) and sends that number to Save, so the rules are the same here:
/// a table inside a code fence is code, the line under the header must hold a pipe, and a column only a
/// wide row has is named "Column N". The shared fixture `tests/fixtures/chat-tables.json` pins both.
pub fn tables(answer: &str) -> Vec<Table> {
    let lines: Vec<&str> = answer.lines().collect();
    let mut out = Vec::new();
    let mut fence: Option<&str> = None;
    let mut i = 0;
    while i < lines.len() {
        if let Some(marker) = fence_marker(lines[i]) {
            match fence {
                None => fence = Some(marker),
                Some(open) if open == marker => fence = None,
                Some(_) => {}
            }
            i += 1;
            continue;
        }
        let next = lines.get(i + 1).copied().unwrap_or("");
        if fence.is_some() || !lines[i].contains('|') || !next.contains('|') {
            i += 1;
            continue;
        }
        let header = split_row(lines[i]);
        let delimiter = split_row(next);
        if delimiter.len() != header.len() || !delimiter.iter().all(|c| is_alignment_cell(c)) {
            i += 1;
            continue;
        }
        let mut rows = vec![header];
        let mut j = i + 2;
        while j < lines.len() && !lines[j].trim().is_empty() && lines[j].contains('|') {
            rows.push(split_row(lines[j]));
            j += 1;
        }
        let width = rows.iter().map(Vec::len).max().unwrap_or(0);
        for column in rows[0].len()..width {
            rows[0].push(format!("Column {}", column + 1));
        }
        for row in &mut rows {
            row.resize(width, String::new());
        }
        out.push(Table { rows });
        i = j;
    }
    out
}

/// The marker a code-fence line starts with (three backticks or three tildes, indented up to three
/// spaces), as the UI's `FENCE` pattern reads it.
fn fence_marker(line: &str) -> Option<&'static str> {
    let rest = line.trim_start();
    let indent = line[..line.len() - rest.len()].chars().count();
    ["```", "~~~"]
        .into_iter()
        .find(|m| indent <= 3 && rest.starts_with(m))
}

static BREAK_TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)<br\s*/?>").unwrap());
static LINK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\[([^\]]+)\]\(([^)\s]+)\)").unwrap());
static CODE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"`([^`]*)`").unwrap());
static BOLD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\*\*(.+?)\*\*|__(.+?)__").unwrap());

/// A cell's inline Markdown as the plain words it means, the UI's `inlineText` (`pipeTable.ts`): bold,
/// italic and code marks go, a link keeps its address in brackets, a line break tag is a space;
/// anything else stays as typed. The CSV holds this, so the file is what the screen shows, and the formula
/// guard judges it; a note keeps the raw Markdown.
fn inline_text(cell: &str) -> String {
    let text = BREAK_TAG.replace_all(cell, " ");
    let text = LINK.replace_all(&text, "$1 ($2)");
    let text = CODE.replace_all(&text, "$1");
    let text = BOLD.replace_all(&text, "${1}${2}");
    without_italic(&text).trim().to_string()
}

/// Drops the `*` or `_` around a word or words: the mark opens at the start, after a space or after `(`,
/// and closes before a space, punctuation or the end. A mark inside a word (`snake_case`) stays.
fn without_italic(text: &str) -> String {
    let c: Vec<char> = text.chars().collect();
    let mark = |ch: char| ch == '*' || ch == '_';
    // Where the closing mark of an italic run opened at `open` is.
    let close_of = |open: usize| -> Option<usize> {
        if !c.get(open).copied().is_some_and(mark) {
            return None;
        }
        let first = *c.get(open + 1)?;
        if mark(first) || first.is_whitespace() {
            return None;
        }
        let end = (open + 2..c.len()).find(|&k| mark(c[k]))?;
        let after_ok = c
            .get(end + 1)
            .is_none_or(|&a| a.is_whitespace() || ").,;:!?".contains(a));
        (c[end] == c[open] && after_ok).then_some(end)
    };
    let mut out = String::new();
    let mut i = 0;
    while i < c.len() {
        let at_start = (i == 0).then(|| close_of(0).map(|end| (0, end))).flatten();
        let after_lead = || {
            (c[i].is_whitespace() || c[i] == '(')
                .then(|| close_of(i + 1).map(|end| (i + 1, end)))
                .flatten()
        };
        match at_start.or_else(after_lead) {
            Some((open, end)) => {
                out.extend(&c[i..open]);
                out.extend(&c[open + 1..end]);
                i = end + 1;
            }
            None => {
                out.push(c[i]);
                i += 1;
            }
        }
    }
    out
}

/// The cells of one table line: the outer pipes are optional, `\|` is a pipe in the cell, every cell
/// is trimmed.
fn split_row(line: &str) -> Vec<String> {
    let line = line.trim();
    let line = line.strip_prefix('|').unwrap_or(line);
    let line = match line.strip_suffix('|') {
        Some(rest) if !rest.ends_with('\\') => rest,
        _ => line,
    };
    let mut cells = Vec::new();
    let mut cell = String::new();
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' && chars.peek() == Some(&'|') {
            cell.push('|');
            chars.next();
        } else if c == '|' {
            cells.push(cell.trim().to_string());
            cell.clear();
        } else {
            cell.push(c);
        }
    }
    cells.push(cell.trim().to_string());
    cells
}

/// One cell of the alignment row: dashes, with a colon at either end or both.
fn is_alignment_cell(cell: &str) -> bool {
    let inner = cell.strip_prefix(':').unwrap_or(cell);
    let inner = inner.strip_suffix(':').unwrap_or(inner);
    !inner.is_empty() && inner.chars().all(|c| c == '-')
}

/// The UTF-8 byte order mark: without it Excel shows non-ASCII cells as garbage.
const BOM: char = '\u{FEFF}';

/// `table` as RFC 4180 CSV behind a UTF-8 byte order mark: every record ends CRLF; a field with a comma, semicolon, quote, CR or LF
/// is quoted with its quotes doubled; a cell a spreadsheet could read as a formula is guarded first.
pub fn to_csv(table: &Table) -> String {
    let mut out = String::from(BOM);
    for row in &table.rows {
        let fields: Vec<String> = row.iter().map(|c| quote(&csv_cell(c).0)).collect();
        out.push_str(&fields.join(","));
        out.push_str("\r\n");
    }
    out
}

/// What the CSV holds for a cell (before quoting): the words on screen, then the formula guard; and
/// whether the guard changed them.
pub fn csv_cell(cell: &str) -> (String, bool) {
    let shown = inline_text(cell);
    let safe = guard(&shown);
    let guarded = safe != shown;
    (safe, guarded)
}

/// RFC 4180: a field with a comma, a double quote, CR or LF is enclosed in quotes, its quotes doubled. A
/// semicolon too (d315): a spreadsheet may split on it.
fn quote(field: &str) -> String {
    if field.contains([',', ';', '"', '\r', '\n']) {
        format!("\"{}\"", field.replace('"', "\"\""))
    } else {
        field.to_string()
    }
}

/// `cell` with the formula guard applied (before CSV quoting).
pub fn guard(cell: &str) -> String {
    let risky = cell.starts_with(['=', '+', '-', '@', '\t', '\r']);
    let inner = guard_after_semicolons(cell);
    if risky && !is_plain_number(cell) {
        format!("'{inner}")
    } else {
        inner
    }
}

/// d315: where a spreadsheet splits on ";" (a CSV in some locales, a paste after Text to Columns), what
/// follows a ";" is a cell of its own, and quoting the field doesn't stop that: its quote isn't where that
/// cell starts. So a formula start there (spaces and quotes don't hide it) gets the ' right after the ";".
/// A plain number stays a number.
fn guard_after_semicolons(cell: &str) -> String {
    let mut parts = cell.split(';');
    let mut out = parts.next().unwrap_or_default().to_string();
    for part in parts {
        out.push(';');
        let bare = part.trim_matches(|c| matches!(c, ' ' | '\t' | '\r' | '\n' | '"'));
        if bare.starts_with(['=', '+', '-', '@']) && !is_plain_number(bare) {
            out.push('\'');
        }
        out.push_str(part);
    }
    out
}

/// A number and nothing else: an optional sign, digits (with `,` groups), an optional fraction, an
/// optional exponent. `-5` and `+3.2` are; `-5+3` and `-` are not.
fn is_plain_number(s: &str) -> bool {
    let b = s.as_bytes();
    let digits = |i: &mut usize| {
        let start = *i;
        while *i < b.len() && b[*i].is_ascii_digit() {
            *i += 1;
        }
        *i > start
    };
    let mut i = 0;
    if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
        i += 1;
    }
    let int = digits(&mut i);
    if int {
        while i < b.len() && b[i] == b',' {
            i += 1;
            if !digits(&mut i) {
                return false;
            }
        }
    }
    let mut frac = false;
    if i < b.len() && b[i] == b'.' {
        i += 1;
        frac = digits(&mut i);
        if !frac {
            return false;
        }
    }
    if !int && !frac {
        return false;
    }
    if i < b.len() && (b[i] == b'e' || b[i] == b'E') {
        i += 1;
        if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
            i += 1;
        }
        if !digits(&mut i) {
            return false;
        }
    }
    i == b.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(rows: &[&[&str]]) -> Table {
        Table {
            rows: rows
                .iter()
                .map(|r| r.iter().map(|c| c.to_string()).collect())
                .collect(),
        }
    }

    // ---- finding the tables

    #[test]
    fn a_pipe_table_is_found_in_an_answer() {
        let a = "Here are the totals:\n\n| Name | Total |\n|---|---|\n| Ann | 3 |\n| Bo | 5 |\n\nThat is all.";
        assert_eq!(
            tables(a),
            vec![t(&[&["Name", "Total"], &["Ann", "3"], &["Bo", "5"]])]
        );
    }

    #[test]
    fn the_alignment_row_is_not_data() {
        let a = "| A | B | C |\n|:---|:---:|---:|\n| 1 | 2 | 3 |";
        assert_eq!(tables(a), vec![t(&[&["A", "B", "C"], &["1", "2", "3"]])]);
    }

    #[test]
    fn cells_are_trimmed_and_the_outer_pipes_are_optional() {
        let a = "A | B\n--- | ---\n  x  |  y ";
        assert_eq!(tables(a), vec![t(&[&["A", "B"], &["x", "y"]])]);
    }

    #[test]
    fn an_escaped_pipe_stays_in_its_cell() {
        let a = "| Cmd | Note |\n|---|---|\n| a \\| b | ok |";
        assert_eq!(tables(a), vec![t(&[&["Cmd", "Note"], &["a | b", "ok"]])]);
    }

    #[test]
    fn ragged_rows_are_widened_to_the_widest_row_and_lose_nothing() {
        let a = "| A | B |\n|---|---|\n| 1 |\n| 1 | 2 | 3 |";
        assert_eq!(
            tables(a),
            vec![t(&[
                &["A", "B", "Column 3"],
                &["1", "", ""],
                &["1", "2", "3"]
            ])]
        );
    }

    #[test]
    fn text_with_a_pipe_but_no_alignment_row_is_no_table() {
        assert!(tables("a | b | c\nand a line after it").is_empty());
        assert!(tables("no table here at all").is_empty());
        assert!(tables("").is_empty());
    }

    #[test]
    fn two_tables_are_numbered_in_order() {
        let a = "| A |\n|---|\n| 1 |\n\ntext\n\n| B |\n|---|\n| 2 |";
        let all = tables(a);
        assert_eq!(all.len(), 2);
        assert_eq!(all[0], t(&[&["A"], &["1"]]));
        assert_eq!(all[1], t(&[&["B"], &["2"]]));
    }

    // ---- the UI draws the same tables (parity fixtures; pipeTable.test.ts reads the same files)

    #[test]
    fn the_core_numbers_the_tables_as_the_ui_does() {
        let cases: serde_json::Value =
            serde_json::from_str(include_str!("../../tests/fixtures/chat-tables.json")).unwrap();
        for case in cases.as_array().unwrap() {
            let want: Vec<Vec<Vec<String>>> =
                serde_json::from_value(case["tables"].clone()).unwrap();
            let got: Vec<Vec<Vec<String>>> = tables(case["answer"].as_str().unwrap())
                .into_iter()
                .map(|t| {
                    t.rows
                        .iter()
                        .map(|r| r.iter().map(|c| inline_text(c)).collect())
                        .collect()
                })
                .collect();
            assert_eq!(got, want, "{}", case["name"]);
        }
    }

    #[test]
    fn the_core_guards_the_cells_the_ui_guards() {
        let cases: serde_json::Value =
            serde_json::from_str(include_str!("../../tests/fixtures/chat-guard-cells.json"))
                .unwrap();
        for case in cases.as_array().unwrap() {
            let cell = case["cell"].as_str().unwrap();
            assert_eq!(
                guard(cell) != cell,
                case["guarded"].as_bool().unwrap(),
                "{cell:?}"
            );
        }
    }

    #[test]
    fn the_saved_cell_is_the_text_on_screen_and_the_guard_judges_that() {
        let a = "| F |\n|---|\n| **=1+1** |\n| `-5` |";
        assert_eq!(to_csv(&tables(a)[0]), "\u{FEFF}F\r\n'=1+1\r\n-5\r\n");
    }

    // ---- RFC 4180

    #[test]
    fn every_record_ends_in_crlf() {
        assert_eq!(
            to_csv(&t(&[&["a", "b"], &["c", "d"]])),
            "\u{FEFF}a,b\r\nc,d\r\n"
        );
    }

    #[test]
    fn a_field_with_a_comma_a_quote_or_a_line_break_is_quoted() {
        assert_eq!(
            to_csv(&t(&[&[
                "x,y",
                "say \"hi\"",
                "two\nlines",
                "cr\rhere",
                "plain"
            ]])),
            "\u{FEFF}\"x,y\",\"say \"\"hi\"\"\",\"two\nlines\",\"cr\rhere\",plain\r\n"
        );
    }

    /// d305 (vb-chat9-tsvquote-L1, the file half): Excel unquotes a CSV field, so a cell that starts
    /// with a double quote, or leaves one open, must be one quoted field with its quotes doubled: it
    /// reads back as the text it was, never as a formula, and takes no later cell with it.
    #[test]
    fn a_cell_holding_a_double_quote_is_one_quoted_field_after_the_guard() {
        assert_eq!(
            to_csv(&t(&[&[
                "\"=HYPERLINK(\"http://x\",\"y\")\"",
                "\"=1+1",
                "next"
            ]])),
            "\u{FEFF}\"\"\"=HYPERLINK(\"\"http://x\"\",\"\"y\"\")\"\"\",\"\"\"=1+1\",next\r\n"
        );
        assert_eq!(
            to_csv(&t(&[&["=HYPERLINK(\"u\")"]])),
            "\u{FEFF}\"'=HYPERLINK(\"\"u\"\")\"\r\n"
        );
    }

    #[test]
    fn an_empty_field_is_empty_not_quoted() {
        assert_eq!(to_csv(&t(&[&["a", "", "c"]])), "\u{FEFF}a,,c\r\n");
    }

    // ---- the formula guard

    #[test]
    fn a_cell_a_spreadsheet_reads_as_a_formula_is_made_text() {
        for c in [
            "=1+1",
            "+SUM(A1)",
            "-cmd|' /C calc'!A0",
            "@SUM(A1)",
            "\tsneaky",
            "\rsneaky",
        ] {
            assert_eq!(guard(c), format!("'{c}"), "{c:?}");
        }
    }

    #[test]
    fn a_plain_number_stays_a_number() {
        for c in [
            "-5",
            "+3.2",
            "5",
            "0.5",
            ".5",
            "-0.25",
            "-1,234.50",
            "+1e3",
            "-2.5E-3",
        ] {
            assert_eq!(guard(c), c, "{c:?}");
        }
    }

    #[test]
    fn a_number_with_more_after_it_is_not_a_plain_number() {
        for c in ["-5+3", "+3.2x", "-", "+", "-1,", "--5", "-5e", "+.", "=5"] {
            assert_eq!(guard(c), format!("'{c}"), "{c:?}");
        }
    }

    #[test]
    fn an_ordinary_cell_is_untouched() {
        for c in [
            "",
            "hello",
            "5 apples",
            "a=b",
            "x-y",
            "name@example.com",
            "12:30",
        ] {
            assert_eq!(guard(c), c, "{c:?}");
        }
    }

    // ---- d315: where a spreadsheet splits on ";" (not tried in Excel)

    /// The pieces such a spreadsheet makes of `csv`: split on ";" and line ends, a quote a text qualifier
    /// only where it starts a piece.
    fn split_on_semicolons(csv: &str) -> Vec<String> {
        let mut pieces = vec![String::new()];
        let mut chars = csv.trim_start_matches('\u{FEFF}').chars().peekable();
        let (mut quoted, mut start) = (false, true);
        while let Some(c) = chars.next() {
            let piece = pieces.last_mut().unwrap();
            if quoted {
                match c {
                    '"' if chars.peek() == Some(&'"') => piece.push(chars.next().unwrap()),
                    '"' => quoted = false,
                    _ => piece.push(c),
                }
                continue;
            }
            match c {
                '"' if start => (quoted, start) = (true, false),
                ';' | '\r' | '\n' => {
                    pieces.push(String::new());
                    start = true;
                }
                _ => {
                    piece.push(c);
                    start = false;
                }
            }
        }
        pieces
    }

    #[test]
    fn a_field_with_a_semicolon_is_quoted() {
        assert_eq!(
            to_csv(&t(&[&["a;b", "a;-5", "plain"]])),
            "\u{FEFF}\"a;b\",\"a;-5\",plain\r\n"
        );
    }

    #[test]
    fn a_formula_start_after_a_semicolon_gets_the_guard() {
        for (cell, want) in [
            ("a;=1+1", "a;'=1+1"),
            ("a;\"=1+1\"", "a;'\"=1+1\""),
            ("a; =1+1", "a;' =1+1"),
            (";@SUM(A1)", ";'@SUM(A1)"),
            ("=x;+y", "'=x;'+y"),
            ("a;-5;=1", "a;-5;'=1"),
            ("a;-5", "a;-5"),
            ("a; -1,234;b", "a; -1,234;b"),
            ("a;b", "a;b"),
        ] {
            assert_eq!(guard(cell), want, "{cell:?}");
        }
    }

    #[test]
    fn no_piece_split_on_semicolons_starts_a_formula_in_any_column() {
        let cells = [
            "a;=1+1",
            "a;\"=1+1\"",
            "a; =1+1",
            "a;+SUM(A1);@x",
            "a;",
            "\";=1+1",
        ];
        for cell in cells {
            for row in [[cell, "x", "y"], ["x", cell, "y"], ["x", "y", cell]] {
                let csv = to_csv(&t(&[&row, &row]));
                for piece in split_on_semicolons(&csv) {
                    assert!(
                        !piece.trim_start().starts_with(['=', '+', '-', '@']),
                        "{cell:?}: piece {piece:?} of {csv:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn the_guard_comes_before_the_quoting() {
        assert_eq!(to_csv(&t(&[&["=a,b"]])), "\u{FEFF}\"'=a,b\"\r\n");
        assert_eq!(to_csv(&t(&[&["-5", "=1+1"]])), "\u{FEFF}-5,'=1+1\r\n");
    }
}
