//! Which project an `hived --mcp` serves: the nearest `hive.toml` at or above the working
//! directory (a worktree has its own copy, so it counts), named by its `project.name`.
//! Its root is the main checkout, even from a task worktree: that is where the board file is.

use std::path::{Path, PathBuf};
use std::process::Command;

/// A project found on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Project {
    /// `project.name` in `hive.toml`.
    pub name: String,
    /// The same folder in the project's main checkout ([`main_checkout`]): `projects.root`,
    /// and where `.hive/board.md` lives.
    pub root: PathBuf,
    /// The directory holding the `hive.toml` found (a task worktree's own, say).
    pub dir: PathBuf,
    /// The `hive.toml` text, for the `projects` table.
    pub config: String,
}

#[derive(Debug, thiserror::Error)]
pub enum FindError {
    #[error("no hive.toml in {0} or its parents")]
    NotFound(PathBuf),
    #[error("{0} has no `name` under `[project]`")]
    NoName(PathBuf),
    #[error("can't read {0}: {1}")]
    Read(PathBuf, std::io::Error),
}

/// Looks for `hive.toml` in `start` and then each parent.
pub fn find(start: &Path) -> Result<Project, FindError> {
    for dir in start.ancestors() {
        let path = dir.join("hive.toml");
        if !path.is_file() {
            continue;
        }
        let config =
            std::fs::read_to_string(&path).map_err(|e| FindError::Read(path.clone(), e))?;
        let name = project_name(&config).ok_or(FindError::NoName(path))?;
        return Ok(Project {
            name,
            root: main_checkout(dir),
            dir: dir.to_path_buf(),
            config,
        });
    }
    Err(FindError::NotFound(start.to_path_buf()))
}

/// `dir`'s counterpart in the main checkout of its git repository: the parent of
/// `git rev-parse --git-common-dir`, plus `dir`'s place inside its own worktree. In the main
/// checkout that is `dir` itself; in a task worktree it is the same folder in the main one.
/// Outside git, or when git can't say (a bare repository, a separate git dir), `dir`.
pub fn main_checkout(dir: &Path) -> PathBuf {
    let resolve = || -> Option<PathBuf> {
        let here = dir.canonicalize().ok()?;
        let common = here
            .join(git(&here, "--git-common-dir")?)
            .canonicalize()
            .ok()?;
        if common.file_name()? != ".git" {
            return None;
        }
        let top = Path::new(&git(&here, "--show-toplevel")?)
            .canonicalize()
            .ok()?;
        let inside = here.strip_prefix(&top).ok()?;
        Some(common.parent()?.join(inside))
    };
    resolve().unwrap_or_else(|| dir.to_path_buf())
}

/// The branch `dir`'s checkout is on when that isn't the repository's default branch
/// (`origin/HEAD`, else `main`, else `master`), or `"detached HEAD"`. `None` on the default
/// branch, or outside git. The board mirror only syncs on the default branch, so it never
/// writes into a task branch's working tree.
pub fn off_default_branch(dir: &Path) -> Option<String> {
    let run = |args: &[&str]| -> Option<String> {
        let out = Command::new("git")
            .args(args)
            .current_dir(dir)
            .output()
            .ok()?;
        let text = String::from_utf8(out.stdout).ok()?;
        let text = text.trim();
        (out.status.success() && !text.is_empty()).then(|| text.to_string())
    };
    run(&["rev-parse", "--git-dir"])?;
    let Some(head) = run(&["symbolic-ref", "--quiet", "--short", "HEAD"]) else {
        return Some("detached HEAD".to_string());
    };
    let default = run(&[
        "symbolic-ref",
        "--quiet",
        "--short",
        "refs/remotes/origin/HEAD",
    ])
    .and_then(|r| r.strip_prefix("origin/").map(str::to_string))
    .or_else(|| {
        ["main", "master"].into_iter().find_map(|b| {
            run(&[
                "rev-parse",
                "--verify",
                "--quiet",
                &format!("refs/heads/{b}"),
            ])
            .map(|_| b.to_string())
        })
    })?;
    (head != default).then_some(head)
}

/// `git rev-parse <arg>` in `dir`, trimmed; `None` if git fails or isn't there.
fn git(dir: &Path, arg: &str) -> Option<String> {
    let out = Command::new("git")
        .args(["rev-parse", arg])
        .current_dir(dir)
        .output()
        .ok()?;
    let text = String::from_utf8(out.stdout).ok()?;
    let text = text.trim();
    (out.status.success() && !text.is_empty()).then(|| text.to_string())
}

/// `name` under `[project]`, read the way the hook scripts read `hive.toml` (docs/config.md):
/// one `key = "value"` per line.
pub fn project_name(config: &str) -> Option<String> {
    let mut in_project = false;
    for line in config.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_project = line == "[project]";
            continue;
        }
        if !in_project {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        if key.trim() != "name" {
            continue;
        }
        let value = value.trim();
        let value = value.strip_prefix('"')?;
        let end = value.find('"')?;
        let name = &value[..end];
        return (!name.is_empty()).then(|| name.to_string());
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_name_under_project_only() {
        let config = "[checks]\nname = \"wrong\"\n\n[project]\n# comment\nname = \"kiln\"  # trailing\nspec = \"PLAN.md\"\n";
        assert_eq!(project_name(config).as_deref(), Some("kiln"));
        assert_eq!(project_name("[project]\nspec = \"x\"\n"), None);
        assert_eq!(project_name("[project]\nname = \"\"\n"), None);
        assert_eq!(project_name("name = \"top\"\n"), None);
    }

    #[test]
    fn reads_hives_own_config() {
        let config = include_str!("../../../hive.toml");
        assert_eq!(project_name(config).as_deref(), Some("hive"));
    }

    #[test]
    fn finds_the_nearest_hive_toml_above() {
        let tmp = std::env::temp_dir().join(format!("hived-mcp-find-{}", std::process::id()));
        let deep = tmp.join("proj/src/deep");
        std::fs::create_dir_all(&deep).unwrap();
        std::fs::write(tmp.join("proj/hive.toml"), "[project]\nname = \"demo\"\n").unwrap();

        let p = find(&deep).unwrap();
        assert_eq!(p.name, "demo");
        assert_eq!(p.root, tmp.join("proj"), "outside git, the folder itself");
        assert_eq!(p.dir, tmp.join("proj"));

        std::fs::write(tmp.join("proj/hive.toml"), "[project]\n").unwrap();
        assert!(matches!(find(&deep), Err(FindError::NoName(_))));

        std::fs::remove_dir_all(&tmp).unwrap();
    }
}
