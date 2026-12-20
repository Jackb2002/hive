//! Which project an `hived --mcp` serves: the nearest `hive.toml` at or above the working
//! directory (a worktree has its own copy, so it counts), named by its `project.name`.

use std::path::{Path, PathBuf};

/// A project found on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Project {
    /// `project.name` in `hive.toml`.
    pub name: String,
    /// The directory holding `hive.toml`.
    pub root: PathBuf,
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
            root: dir.to_path_buf(),
            config,
        });
    }
    Err(FindError::NotFound(start.to_path_buf()))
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
        assert_eq!(p.root, tmp.join("proj"));

        std::fs::write(tmp.join("proj/hive.toml"), "[project]\n").unwrap();
        assert!(matches!(find(&deep), Err(FindError::NoName(_))));

        std::fs::remove_dir_all(&tmp).unwrap();
    }
}
