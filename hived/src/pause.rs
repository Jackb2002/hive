//! The pause switch (T14, docs/components/hooks.md#pause): a marker file `hive-paused` in the
//! project's git common dir, so every worktree sees the same state and the gates read it with
//! no network call. Present = paused. Content: one JSON line `{"since": <UTC ISO>, "by": <who>}`.

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const MARKER: &str = "hive-paused";

/// A paused project: since when, and who paused it (`dashboard`, `panel`, `skill`, ...).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Paused {
    pub since: String,
    pub by: String,
}

/// The git common dir of the project at `root` (the main checkout's `.git`), or `None`.
pub fn common_dir(root: &Path) -> Option<PathBuf> {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["rev-parse", "--path-format=absolute", "--git-common-dir"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8(o.stdout).ok());
    if let Some(dir) = out.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
        return Some(PathBuf::from(dir));
    }
    let dot_git = root.join(".git");
    dot_git.is_dir().then_some(dot_git)
}

fn marker(root: &Path) -> Option<PathBuf> {
    common_dir(root).map(|d| d.join(MARKER))
}

/// The pause state of the project at `root`; `None` when it isn't paused. A marker with
/// unreadable content still counts as paused.
pub fn read(root: &Path) -> Option<Paused> {
    let text = std::fs::read_to_string(marker(root)?).ok()?;
    Some(serde_json::from_str(text.trim()).unwrap_or(Paused {
        since: String::new(),
        by: "unknown".into(),
    }))
}

/// Pauses the project. Idempotent: an existing marker is kept (it keeps its `since`).
/// Returns the state and whether this call changed it.
pub fn pause(root: &Path, by: &str) -> Result<(Paused, bool)> {
    if let Some(p) = read(root) {
        return Ok((p, false));
    }
    let path = marker(root).context("the project has no git directory to hold the pause marker")?;
    let state = Paused {
        since: crate::store::time::now(),
        by: by.to_string(),
    };
    std::fs::write(&path, format!("{}\n", serde_json::to_string(&state)?))
        .with_context(|| format!("writing {}", path.display()))?;
    Ok((state, true))
}

/// Resumes the project. Idempotent. Returns whether this call changed it.
pub fn resume(root: &Path) -> Result<bool> {
    let Some(path) = marker(root) else {
        return Ok(false);
    };
    match std::fs::remove_file(&path) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e).with_context(|| format!("removing {}", path.display())),
    }
}
