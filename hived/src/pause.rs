//! The pause switch (T14, docs/components/hooks.md#pause): a marker file `hive-paused` in the
//! project's git common dir, so every worktree sees the same state and the gates read it with
//! no network call. Present = paused. Content: one JSON line `{"since": <UTC ISO>, "by": <who>}`.

use crate::mcp::project::{Repo, look_for_repo, real_path};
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
    // The ordinary cases need no git (see `look_for_repo`).
    if let Ok(here) = real_path(root) {
        match look_for_repo(&here) {
            Repo::Main(git) => return Some(git),
            Repo::Outside => return None,
            Repo::AskGit => {}
        }
    }
    // GIT_DIR and friends in hived's own environment must not point it at another repo.
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["rev-parse", "--git-common-dir"])
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_COMMON_DIR")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8(o.stdout).ok());
    if let Some(dir) = out.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
        // Relative answers (`.git`) are relative to `root`; `join` keeps absolute ones as they are.
        return Some(root.join(dir));
    }
    let dot_git = root.join(".git");
    dot_git.is_dir().then_some(dot_git)
}

fn marker(root: &Path) -> Option<PathBuf> {
    common_dir(root).map(|d| d.join(MARKER))
}

/// The pause state of the project at `root`; `None` when it isn't paused. Anything at the
/// marker's path counts as paused, as it does for the gate (`[ -e ] || [ -L ]` in
/// scripts/lib.sh): a marker with unreadable content, a directory or a symlink included.
pub fn read(root: &Path) -> Option<Paused> {
    let path = marker(root)?;
    std::fs::symlink_metadata(&path).ok()?;
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    Some(serde_json::from_str(text.trim()).unwrap_or(Paused {
        since: String::new(),
        by: "unknown".into(),
    }))
}

/// Why pausing failed: the project has no git dir (the caller's mistake), or the write failed.
#[derive(Debug, thiserror::Error)]
pub enum PauseError {
    #[error("the project has no git directory to hold the pause marker")]
    NoGit,
    #[error(transparent)]
    Other(#[from] anyhow::Error),
}

/// Pauses the project. Idempotent: an existing marker is kept (it keeps its `since`).
/// Returns the state and whether this call changed it.
/// The marker is created with `create_new`, so of two pauses at once only one writes it, and an
/// existing symlink at its path (even a dangling one) is never written through.
pub fn pause(root: &Path, by: &str) -> std::result::Result<(Paused, bool), PauseError> {
    use std::io::Write;
    let path = marker(root).ok_or(PauseError::NoGit)?;
    let state = Paused {
        since: crate::store::time::now(),
        by: by.to_string(),
    };
    let mut f = match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
    {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            return Ok((read(root).unwrap_or(state), false));
        }
        Err(e) => {
            return Err(anyhow::Error::from(e)
                .context(format!("writing {}", path.display()))
                .into());
        }
    };
    f.write_all(format!("{}\n", serde_json::to_string(&state).context("encoding")?).as_bytes())
        .with_context(|| format!("writing {}", path.display()))?;
    Ok((state, true))
}

/// Resumes the project. Idempotent. Returns whether this call changed it.
pub fn resume(root: &Path) -> Result<bool> {
    let Some(path) = marker(root) else {
        return Ok(false);
    };
    // A directory at the marker's path counts as paused (see `read`), so resuming removes it.
    let is_dir = std::fs::symlink_metadata(&path)
        .map(|m| m.is_dir())
        .unwrap_or(false);
    let removed = if is_dir {
        std::fs::remove_dir_all(&path)
    } else {
        std::fs::remove_file(&path)
    };
    match removed {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e).with_context(|| format!("removing {}", path.display())),
    }
}
