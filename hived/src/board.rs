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
fn task_heading(head: &str) -> Option<(&str, &str)> {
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

fn list(value: &str) -> Vec<String> {
    if value.is_empty() || value == "none" {
        return vec![];
    }
    value
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .collect()
}

fn none_or(value: &str) -> Option<String> {
    (!value.is_empty() && value != "none").then(|| value.to_string())
}

/// Writes a board in the canonical format. `parse(&render(b)) == b` for any parsed board.
pub fn render(board: &Board) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "# Board: {}", board.project);
    if !board.rules.is_empty() {
        out.push_str("\n## Rules\n");
        for r in &board.rules {
            let _ = writeln!(out, "- {r}");
        }
    }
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
        let _ = writeln!(out, "- files: {}", joined(&t.files));
        let _ = writeln!(out, "- spec: {}", t.spec);
        out.push_str("- done-when:\n");
        for c in &t.done_when {
            let _ = writeln!(out, "  - [{}] {}", if c.done { "x" } else { " " }, c.text);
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
    fn render_round_trips() {
        let b = parse(SAMPLE).unwrap();
        assert_eq!(parse(&render(&b)).unwrap(), b);
        assert_eq!(render(&b), SAMPLE);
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
