//! `.hive/board.md` parser and writer (docs/board-format.md).
//! hived imports a v0 board with [`parse`] and keeps the file current with [`render`].

use crate::model::{CheckItem, Stage, Task};
use std::fmt::Write as _;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Board {
    /// From `# Board: <project>`.
    pub project: String,
    /// The optional `## Rules` list, one entry per item.
    pub rules: Vec<String>,
    pub tasks: Vec<Task>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("board.md line {line}: {message}")]
pub struct BoardError {
    pub line: usize,
    pub message: String,
}

fn err(line: usize, message: impl Into<String>) -> BoardError {
    BoardError {
        line,
        message: message.into(),
    }
}

enum Section {
    Preamble,
    Rules,
    Task,
    /// A `##` section that is neither Rules nor a task: ignored, for forward compatibility.
    Other,
}

/// Parses a board. Strict about what it understands (stages, task ids, field names,
/// checklist items) so a malformed board fails loudly instead of being half-imported.
pub fn parse(text: &str) -> Result<Board, BoardError> {
    let mut board = Board::default();
    let mut section = Section::Preamble;
    let mut in_done_when = false;
    // Line where the current task's heading is, to report a missing status.
    let mut task_line = 0;
    let mut has_status = false;
    let mut heading_lines = vec![];

    let finish_task = |board: &Board, has_status: bool, task_line: usize| {
        if !board.tasks.is_empty() && !has_status {
            return Err(err(task_line, "task has no `- status:` line"));
        }
        Ok(())
    };

    for (i, raw) in text.lines().enumerate() {
        let n = i + 1;
        let line = raw.trim_end();
        if line.trim().is_empty() {
            continue;
        }

        if let Some(name) = line.strip_prefix("# Board:") {
            if !board.project.is_empty() {
                return Err(err(n, "second `# Board:` heading"));
            }
            board.project = name.trim().to_string();
            continue;
        }
        if let Some(head) = line.strip_prefix("## ") {
            if matches!(section, Section::Task) {
                finish_task(&board, has_status, task_line)?;
            }
            in_done_when = false;
            let head = head.trim();
            if head == "Rules" {
                section = Section::Rules;
            } else if let Some((id, title)) = task_heading(head) {
                if board.tasks.iter().any(|t| t.id == id) {
                    return Err(err(n, format!("task id {id} is used twice")));
                }
                board.tasks.push(Task {
                    id: id.to_string(),
                    title: title.to_string(),
                    stage: Stage::Planned,
                    depends: vec![],
                    owner: None,
                    files: vec![],
                    spec: String::new(),
                    done_when: vec![],
                    role: None,
                });
                section = Section::Task;
                task_line = n;
                heading_lines.push(n);
                has_status = false;
            } else {
                section = Section::Other;
            }
            continue;
        }

        match section {
            Section::Preamble | Section::Other => {}
            Section::Rules => {
                let item = line
                    .strip_prefix("- ")
                    .ok_or_else(|| err(n, "expected a `- ` list item under ## Rules"))?;
                board.rules.push(item.trim().to_string());
            }
            Section::Task => {
                let task = board.tasks.last_mut().expect("in a task section");
                let indented = line.starts_with(' ') || line.starts_with('\t');
                if indented && in_done_when {
                    task.done_when.push(check_item(line.trim(), n)?);
                    continue;
                }
                let field = line
                    .strip_prefix("- ")
                    .and_then(|f| f.split_once(':'))
                    .ok_or_else(|| err(n, format!("expected `- field: value`, got `{line}`")))?;
                let (name, value) = (field.0.trim(), field.1.trim());
                in_done_when = false;
                match name {
                    "status" => {
                        task.stage = value.parse().map_err(|e| err(n, format!("{e}")))?;
                        has_status = true;
                    }
                    "depends" => task.depends = list(value),
                    "owner" => task.owner = none_or(value),
                    "role" => {
                        task.role = none_or(value)
                            .map(|r| r.parse())
                            .transpose()
                            .map_err(|e| err(n, format!("{e}")))?;
                    }
                    "files" => task.files = list(value),
                    "spec" => task.spec = value.to_string(),
                    "done-when" => {
                        if !value.is_empty() {
                            return Err(err(n, "done-when items go on the indented lines below"));
                        }
                        in_done_when = true;
                    }
                    other => return Err(err(n, format!("unknown task field `{other}`"))),
                }
            }
        }
    }
    if matches!(section, Section::Task) {
        finish_task(&board, has_status, task_line)?;
    }
    for (t, line) in board.tasks.iter().zip(&heading_lines) {
        if let Some(d) = t
            .depends
            .iter()
            .find(|d| !board.tasks.iter().any(|o| &o.id == *d))
        {
            return Err(err(*line, format!("{} depends on unknown task {d}", t.id)));
        }
    }
    Ok(board)
}

/// `T12: title` → (`T12`, `title`).
pub(crate) fn task_heading(head: &str) -> Option<(&str, &str)> {
    let (id, title) = head.split_once(':')?;
    let digits = id.strip_prefix('T')?;
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some((id, title.trim()))
}

fn check_item(item: &str, n: usize) -> Result<CheckItem, BoardError> {
    let rest = item
        .strip_prefix("- [")
        .ok_or_else(|| err(n, "expected a `- [ ]` checklist item under done-when"))?;
    let (mark, text) = rest
        .split_once(']')
        .ok_or_else(|| err(n, "unclosed checkbox"))?;
    let done = match mark {
        " " => false,
        "x" | "X" => true,
        _ => return Err(err(n, format!("bad checkbox `[{mark}]`"))),
    };
    Ok(CheckItem::new(text.trim(), done))
}

/// A comma list (`depends`, `files`). Commas inside `{…}` belong to a glob (`src/{a,b}.rs`)
/// and don't split it.
pub fn list(value: &str) -> Vec<String> {
    if value.is_empty() || value == "none" {
        return vec![];
    }
    let mut out = vec![];
    let mut depth = 0usize;
    let mut start = 0;
    for (i, c) in value.char_indices() {
        match c {
            '{' => depth += 1,
            '}' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                out.push(&value[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    out.push(&value[start..]);
    out.into_iter()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .collect()
}

fn none_or(value: &str) -> Option<String> {
    (!value.is_empty() && value != "none").then(|| value.to_string())
}

/// What a board file holds that [`Board`] doesn't: free text between the title and the first
/// section, and `##` sections that are neither Rules nor tasks (notes, say). hived keeps them
/// when it writes the file back ([`render_keeping`]).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Extras {
    /// Lines between `# Board:` and the first `##` heading, trimmed.
    pub preamble: String,
    /// Each unknown section from its heading on (trimmed), with the id of the task it followed
    /// (`None`: before every task).
    pub sections: Vec<(Option<String>, String)>,
}

/// Picks out a board file's [`Extras`]. Never fails: it only sorts lines by heading, so it
/// works on a board that doesn't [`parse`] too.
pub fn extras(text: &str) -> Extras {
    let mut ex = Extras::default();
    let mut preamble = vec![];
    let mut in_preamble = true;
    let mut last_task: Option<String> = None;
    let mut current: Option<Vec<&str>> = None;
    let flush = |ex: &mut Extras, current: &mut Option<Vec<&str>>, after: &Option<String>| {
        if let Some(lines) = current.take() {
            ex.sections
                .push((after.clone(), lines.join("\n").trim().to_string()));
        }
    };
    for raw in text.lines() {
        let line = raw.trim_end();
        if line.starts_with("# Board:") {
            continue;
        }
        if let Some(head) = line.strip_prefix("## ") {
            in_preamble = false;
            flush(&mut ex, &mut current, &last_task);
            let head = head.trim();
            if let Some((id, _)) = task_heading(head) {
                last_task = Some(id.to_string());
            } else if head != "Rules" {
                current = Some(vec![line]);
            }
            continue;
        }
        if in_preamble {
            preamble.push(line);
        } else if let Some(lines) = current.as_mut() {
            lines.push(line);
        }
    }
    flush(&mut ex, &mut current, &last_task);
    ex.preamble = preamble.join("\n").trim().to_string();
    ex
}

/// Writes a board in the canonical format. `parse(&render(b)) == b` for any parsed board.
pub fn render(board: &Board) -> String {
    render_keeping(board, &Extras::default())
}

/// [`render`], with `extras` back where they were: the preamble under the title, each unknown
/// section after the task it followed (at the end if that task is gone).
/// `extras(&render_keeping(b, e)) == e` when every section's task is on the board.
pub fn render_keeping(board: &Board, extras: &Extras) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "# Board: {}", board.project);
    if !extras.preamble.is_empty() {
        let _ = writeln!(out, "\n{}", extras.preamble);
    }
    if !board.rules.is_empty() {
        out.push_str("\n## Rules\n");
        for r in &board.rules {
            let _ = writeln!(out, "- {r}");
        }
    }
    let sections_after = |out: &mut String, after: Option<&str>| {
        for (_, text) in extras
            .sections
            .iter()
            .filter(|(a, _)| a.as_deref() == after)
        {
            let _ = writeln!(out, "\n{text}");
        }
    };
    sections_after(&mut out, None);
    let joined = |v: &[String]| {
        if v.is_empty() {
            "none".to_string()
        } else {
            v.join(", ")
        }
    };
    for t in &board.tasks {
        let _ = writeln!(out, "\n## {}: {}", t.id, t.title);
        let _ = writeln!(out, "- status: {}", t.stage);
        let _ = writeln!(out, "- depends: {}", joined(&t.depends));
        let _ = writeln!(out, "- owner: {}", t.owner.as_deref().unwrap_or("none"));
        // Only written when set, so boards without roles read exactly as before.
        if let Some(role) = t.role {
            let _ = writeln!(out, "- role: {role}");
        }
        let _ = writeln!(out, "- files: {}", joined(&t.files));
        let _ = writeln!(out, "- spec: {}", t.spec);
        out.push_str("- done-when:\n");
        for c in &t.done_when {
            let _ = writeln!(out, "  - [{}] {}", if c.done { "x" } else { " " }, c.text);
        }
        sections_after(&mut out, Some(&t.id));
    }
    for (after, text) in &extras.sections {
        if after
            .as_deref()
            .is_some_and(|a| !board.tasks.iter().any(|t| t.id == a))
        {
            let _ = writeln!(out, "\n{text}");
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "\
# Board: kiln

## Rules
- Only T4 may change `Cargo.toml` or `Cargo.lock`.
- Every public function has a doc comment.

## T1: Define the tool trait
- status: done
- depends: none
- owner: none
- files: crates/kiln-core/**
- spec: docs/specs/core.md#tool-trait
- done-when:
  - [x] `Tool` trait compiles with the methods in the spec
  - [x] unit test registers a dummy tool

## T2: App shell
- status: needs-you
- depends: T1
- owner: wt/app-shell
- files: crates/kiln-app/**, assets/icons/*.png
- spec: docs/specs/app.md
- done-when:
  - [x] window opens in the test harness
  - [ ] Manual check: the app's menu lists the dummy tool

## T3: Process monitor
- status: planned
- depends: T1, T2
- owner: none
- files: crates/kiln-procmon/**
- spec: docs/specs/procmon.md
- done-when:
  - [ ] lists processes in a unit test
";

    #[test]
    fn parses_sample_board() {
        let b = parse(SAMPLE).unwrap();
        assert_eq!(b.project, "kiln");
        assert_eq!(b.rules.len(), 2);
        assert!(b.rules[0].starts_with("Only T4"));
        assert_eq!(b.tasks.len(), 3);

        let t2 = &b.tasks[1];
        assert_eq!((t2.id.as_str(), t2.title.as_str()), ("T2", "App shell"));
        assert_eq!(t2.stage, Stage::NeedsYou);
        assert_eq!(t2.depends, ["T1"]);
        assert_eq!(t2.owner.as_deref(), Some("wt/app-shell"));
        assert_eq!(t2.files, ["crates/kiln-app/**", "assets/icons/*.png"]);
        assert_eq!(t2.done_when.len(), 2);
        assert!(t2.done_when[1].manual && !t2.done_when[1].done);
        assert_eq!(t2.manual_open(), 1);

        assert_eq!(b.tasks[0].owner, None);
        assert!(b.tasks[0].depends.is_empty());
        assert_eq!(b.tasks[2].depends, ["T1", "T2"]);
        assert_eq!(b.tasks[0].manual_open(), 0);
    }

    #[test]
    fn lists_keep_commas_inside_braces() {
        assert_eq!(list("src/{a,b}.rs, docs/**"), ["src/{a,b}.rs", "docs/**"]);
        assert_eq!(list("T1,T2"), ["T1", "T2"]);
        assert_eq!(list("none"), Vec::<String>::new());
    }

    #[test]
    fn render_round_trips() {
        let b = parse(SAMPLE).unwrap();
        assert_eq!(parse(&render(&b)).unwrap(), b);
        assert_eq!(render(&b), SAMPLE);
    }

    #[test]
    fn keeps_preamble_and_unknown_sections() {
        let text = "\
# Board: kiln

Planned by the organiser.

## Rules
- one rule

## Notes
- first note

  more

## T1: a
- status: planned
- depends: none
- owner: none
- files: none
- spec: s
- done-when:
  - [ ] x

## Later
Ideas for after T1.
";
        let b = parse(text).unwrap();
        let ex = extras(text);
        assert_eq!(ex.preamble, "Planned by the organiser.");
        assert_eq!(
            ex.sections,
            vec![
                (None, "## Notes\n- first note\n\n  more".to_string()),
                (
                    Some("T1".into()),
                    "## Later\nIdeas for after T1.".to_string()
                ),
            ]
        );
        assert_eq!(render_keeping(&b, &ex), text);
        assert_eq!(extras(&render_keeping(&b, &ex)), ex);
        // A section whose task is gone moves to the end rather than vanishing.
        let empty = Board {
            project: "kiln".into(),
            ..Board::default()
        };
        assert!(render_keeping(&empty, &ex).ends_with("## Later\nIdeas for after T1.\n"));
    }

    #[test]
    fn role_round_trips_and_is_only_written_when_set() {
        let text = "# Board: x\n\n## T1: a\n- status: planned\n- depends: none\n- owner: none\n\
                    - role: designer\n- files: none\n- spec: s\n- done-when:\n";
        let b = parse(text).unwrap();
        assert_eq!(b.tasks[0].role, Some(crate::model::Role::Designer));
        assert_eq!(render(&b), text);
        assert_eq!(parse(&render(&b)).unwrap(), b);
        // `none` is the same as no line, and no role renders no line.
        let none = parse("# Board: x\n## T1: a\n- status: planned\n- role: none\n").unwrap();
        assert_eq!(none.tasks[0].role, None);
        assert!(!render(&none).contains("role"));
        let e = parse("# Board: x\n## T1: a\n- status: planned\n- role: wizard\n").unwrap_err();
        assert_eq!(e.line, 4);
        assert!(e.message.contains("unknown role `wizard`"), "{e}");
    }

    #[test]
    fn board_without_rules() {
        let b = parse("# Board: x\n\n## T1: a\n- status: planned\n- done-when:\n").unwrap();
        assert!(b.rules.is_empty());
        assert_eq!(b.tasks[0].done_when, vec![]);
    }

    #[test]
    fn rejects_bad_boards() {
        let bad = |s: &str| parse(s).unwrap_err();
        assert_eq!(bad("# Board: x\n## T1: a\n- status: doing\n").line, 3);
        assert!(
            bad("# Board: x\n## T1: a\n- depends: none\n")
                .message
                .contains("status")
        );
        assert!(
            bad("# Board: x\n## T1: a\n- status: planned\n## T1: b\n- status: planned\n")
                .message
                .contains("twice")
        );
        assert!(
            bad("# Board: x\n## T1: a\n- status: planned\n- colour: red\n")
                .message
                .contains("unknown task field")
        );
        assert!(
            bad("# Board: x\n## T1: a\n- status: planned\n- depends: T9\n")
                .message
                .contains("unknown task T9")
        );
        assert!(
            bad("# Board: x\n## T1: a\n- status: planned\n- done-when:\n  - [?] hm\n")
                .message
                .contains("checkbox")
        );
    }
}
