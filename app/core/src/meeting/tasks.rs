//! Which of a summary's tasks are ticked: a "[x]" on the task's own line in summary.md, so the
//! file shows it as the meeting's page does. Nothing here adds or changes a task's words.

/// A task's line under "## Tasks": whether it is ticked, and its text.
fn item(line: &str) -> Option<(bool, &str)> {
    let rest = line
        .strip_prefix("- ")
        .or_else(|| line.strip_prefix("* "))
        .or_else(|| line.strip_prefix("+ "))?;
    Some(
        match rest
            .strip_prefix("[x] ")
            .or_else(|| rest.strip_prefix("[X] "))
        {
            Some(text) => (true, text),
            None => (false, rest.strip_prefix("[ ] ").unwrap_or(rest)),
        },
    )
}

/// What makes two lines the same task: the text without "(context: ...)" and "(owner unsure)",
/// which a remade summary may word or mark differently.
fn same(text: &str) -> String {
    let text = text.split(" (context:").next().unwrap_or(text);
    text.replace(" (owner unsure)", "").trim().to_string()
}

/// A heading's level and words, as the page reads it: closing #s are not part of the words.
fn heading(line: &str) -> Option<(usize, &str)> {
    let rest = line.trim_start_matches('#');
    let level = line.len() - rest.len();
    if level == 0 || !rest.starts_with(char::is_whitespace) {
        return None;
    }
    Some((level, rest.trim().trim_end_matches('#').trim_end()))
}

/// The lines of the last "## Tasks" section.
fn section(lines: &[&str]) -> std::ops::Range<usize> {
    let mut at = lines.len()..lines.len();
    let mut fenced = false;
    let mut open = false;
    for (i, line) in lines.iter().enumerate() {
        let line = line.trim_end();
        if line.trim_start().starts_with("```") || line.trim_start().starts_with("~~~") {
            fenced = !fenced;
        }
        let Some((level, words)) = heading(line).filter(|_| !fenced) else {
            continue;
        };
        if level == 2 && words.eq_ignore_ascii_case("tasks") {
            at = i + 1..lines.len();
            open = true;
        } else if open && level <= 2 {
            at.end = i;
            open = false;
        }
    }
    at
}

/// `md` with each task line ticked as `tick` says, given its tick and its text. A line whose tick
/// doesn't change stays exactly as it was.
fn each_task(md: &str, tick: impl Fn(bool, &str) -> bool) -> String {
    let lines: Vec<&str> = md.split('\n').collect();
    let tasks = section(&lines);
    lines
        .iter()
        .enumerate()
        .map(|(i, line)| {
            let end = if line.ends_with('\r') { "\r" } else { "" };
            match item(line.trim_end_matches('\r')).filter(|_| tasks.contains(&i)) {
                Some((was, text)) if tick(was, text) != was => {
                    let mark = if was { "" } else { "[x] " };
                    format!("{}{mark}{text}{end}", &line[..2])
                }
                _ => (*line).to_string(),
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// `md` with the task `task` (its text as on the line, without the box) ticked or not. Other tasks
/// keep what the file says, a tick added by hand included.
pub fn mark(md: &str, task: &str, done: bool) -> String {
    let task = same(task);
    each_task(md, |was, text| if same(text) == task { done } else { was })
}

/// A remade summary, with the tasks that were ticked in the old one and are still in it ticked.
pub fn carry_over(old: &str, new: &str) -> String {
    let lines: Vec<&str> = old.split('\n').collect();
    let done: Vec<String> = section(&lines)
        .filter_map(|i| item(lines[i].trim_end_matches('\r')))
        .filter(|(ticked, _)| *ticked)
        .map(|(_, text)| same(text))
        .collect();
    each_task(new, |was, text| was || done.contains(&same(text)))
}

#[cfg(test)]
mod tests {
    use super::*;

    const MD: &str =
        "## A\n- not a task\n## Tasks\n- Mei: fix (context: x)\n- Sam: book (owner unsure)\n## B\n- Mei: fix";

    #[test]
    fn a_tick_marks_that_task_alone_and_comes_off_again() {
        let ticked = mark(MD, "Mei: fix (context: x)", true);
        assert_eq!(
            ticked,
            MD.replace("- Mei: fix (context", "- [x] Mei: fix (context")
        );
        assert_eq!(mark(&ticked, "Mei: fix", false), MD);
        // A tick added by hand stays when another task changes.
        let by_hand = ticked.replace("- Sam", "- [x] Sam");
        assert_eq!(
            mark(&by_hand, "Mei: fix", false),
            MD.replace("- Sam", "- [x] Sam")
        );
        assert_eq!(
            mark("## Tasks ##\n- Mei: fix", "Mei: fix", true),
            "## Tasks ##\n- [x] Mei: fix"
        );
    }

    #[test]
    fn a_remade_summary_keeps_the_ticks_of_tasks_still_in_it() {
        let old = mark(&mark(MD, "Mei: fix", true), "Sam: book", true);
        let new = "## Tasks\r\n- Sam: book (context: y)\r\n- Mei: fix it now\r\n";
        assert_eq!(
            carry_over(&old, new),
            "## Tasks\r\n- [x] Sam: book (context: y)\r\n- Mei: fix it now\r\n"
        );
        assert_eq!(carry_over("", new), new);
    }
}
