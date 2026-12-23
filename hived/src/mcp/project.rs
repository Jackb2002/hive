//! Which project an `hived --mcp` serves: the nearest `hive.toml` at or above the working
//! directory (a worktree has its own copy, so it counts), named by its `project.name`.
//! Its root is the main checkout, even from a task worktree: that is where the board file is.

use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};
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

/// `path` with symlinks resolved, as `canonicalize`, but on Windows in the everyday form: `D:\x`,
/// not `\\?\D:\x`, which git, the panel and people reading the dashboard don't expect.
pub fn real_path(path: &Path) -> std::io::Result<PathBuf> {
    let p = path.canonicalize()?;
    #[cfg(windows)]
    if let Some(rest) = p.to_str().and_then(|s| s.strip_prefix(r"\\?\"))
        && rest.as_bytes().get(1) == Some(&b':')
    {
        return Ok(PathBuf::from(rest));
    }
    Ok(p)
}

/// `path` as text with `/` between its parts, also on Windows.
fn slashed(path: &Path) -> String {
    let s = path.to_string_lossy();
    if cfg!(windows) {
        s.replace('\\', "/")
    } else {
        s.into_owned()
    }
}

/// Whether `dir` is a scratch folder: under the system temp folder (`$TMPDIR`, on Windows also
/// `%TEMP%`, /tmp, /var/folders, /var/tmp, and their /private forms on macOS) or with a path
/// component named `scratchpad`.
/// The same rule as `hive_is_scratch` in `scripts/events.sh`: `dir` is resolved physically,
/// and compared on path-component boundaries, so /tmpfoo is not scratch.
pub fn is_scratch(dir: &Path) -> bool {
    let vars: &[&str] = if cfg!(windows) {
        &["TMPDIR", "TEMP"]
    } else {
        &["TMPDIR"]
    };
    vars.iter().any(|var| {
        let tmpdir = std::env::var_os(var)
            .filter(|t| !t.is_empty())
            .and_then(|t| real_path(Path::new(&t)).ok());
        is_scratch_with(dir, tmpdir.as_deref())
    })
}

fn is_scratch_with(dir: &Path, tmpdir: Option<&Path>) -> bool {
    let resolved = real_path(dir).unwrap_or_else(|_| dir.to_path_buf());
    let dir = format!("{}/", slashed(&resolved).trim_end_matches('/'));
    if dir.contains("/scratchpad/") {
        return true;
    }
    let fixed = [
        "/tmp",
        "/private/tmp",
        "/var/folders",
        "/private/var/folders",
        "/var/tmp",
        "/private/var/tmp",
    ];
    let tmpdir = tmpdir.map(slashed);
    tmpdir
        .iter()
        .map(String::as_str)
        .chain(fixed)
        .map(|t| t.trim_end_matches('/'))
        .filter(|t| !t.is_empty())
        .any(|t| dir.starts_with(&format!("{t}/")))
}

/// Whether this process would use the live database, `~/.hive/hive.db`: `HIVE_DB` is unset, or
/// names that same file.
pub fn uses_live_db() -> bool {
    uses_live_db_with(std::env::var_os("HIVE_DB"), crate::db::home_dir())
}

fn uses_live_db_with(hive_db: Option<OsString>, home: Option<OsString>) -> bool {
    let Some(hive_db) = hive_db else { return true };
    let Some(home) = home else { return false };
    let live = Path::new(&home).join(".hive").join("hive.db");
    let (db, live) = (resolve(Path::new(&hive_db)), resolve(&live));
    same_path(&db, &live) || same_file(&db, &live)
}

/// Whether two resolved paths are spelled the same. Windows ignores case, which matters here
/// for a part that doesn't exist yet: an existing one comes out of [`resolve`] as on disk.
fn same_path(a: &Path, b: &Path) -> bool {
    if cfg!(windows) {
        slashed(a).to_lowercase() == slashed(b).to_lowercase()
    } else {
        a == b
    }
}

/// Whether two existing paths are the same file (a hard link, say).
#[cfg(unix)]
fn same_file(a: &Path, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    match (std::fs::metadata(a), std::fs::metadata(b)) {
        (Ok(a), Ok(b)) => a.dev() == b.dev() && a.ino() == b.ino(),
        _ => false,
    }
}

#[cfg(windows)]
fn same_file(a: &Path, b: &Path) -> bool {
    matches!((file_id(a), file_id(b)), (Some(a), Some(b)) if a == b)
}

/// The volume and file number Windows gives an existing file, the same for every hard link to it.
#[cfg(windows)]
fn file_id(path: &Path) -> Option<[u32; 3]> {
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::{AsRawHandle, RawHandle};
    #[link(name = "kernel32")]
    unsafe extern "system" {
        // Fills a BY_HANDLE_FILE_INFORMATION, which is 13 32-bit words.
        fn GetFileInformationByHandle(file: RawHandle, info: *mut [u32; 13]) -> i32;
    }
    // Asks for no access to the contents, so it opens a database another process is using.
    let file = std::fs::OpenOptions::new().access_mode(0).open(path).ok()?;
    let mut info = [0u32; 13];
    // SAFETY: the handle is open for the whole call and `info` is the size the call writes.
    let ok = unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) };
    // The volume's serial number, then the file's number on it.
    (ok != 0).then(|| [info[7], info[11], info[12]])
}

/// `path` with symlinks resolved as far as it exists (the file itself may not yet), following
/// a dangling symlink to where it points, and with `.` and `..` worked out past that point.
fn resolve(path: &Path) -> PathBuf {
    resolve_hops(path, 0)
}

fn resolve_hops(path: &Path, hops: u32) -> PathBuf {
    if let Ok(p) = real_path(path) {
        return p;
    }
    if hops < 40
        && let Ok(target) = std::fs::read_link(path)
    {
        let parent = path.parent().unwrap_or(Path::new(""));
        return resolve_hops(&parent.join(target), hops + 1);
    }
    let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) else {
        return path.to_path_buf();
    };
    match path.components().next_back() {
        Some(Component::ParentDir) => {
            let up = resolve_hops(parent, hops);
            up.parent().map(Path::to_path_buf).unwrap_or(up)
        }
        Some(Component::Normal(name)) => resolve_hops(parent, hops).join(name),
        _ => resolve_hops(parent, hops),
    }
}

/// `dir`'s counterpart in the main checkout of its git repository: the parent of
/// `git rev-parse --git-common-dir`, plus `dir`'s place inside its own worktree. In the main
/// checkout that is `dir` itself; in a task worktree it is the same folder in the main one.
/// Outside git, or when git can't say (a bare repository, a separate git dir), `dir`.
pub fn main_checkout(dir: &Path) -> PathBuf {
    let resolve = || -> Option<PathBuf> {
        let here = real_path(dir).ok()?;
        match look_for_repo(&here) {
            Repo::Main(_) => return Some(here),
            Repo::Outside => return None,
            Repo::AskGit => {}
        }
        let common = real_path(&here.join(git(&here, "--git-common-dir")?)).ok()?;
        if common.file_name()? != ".git" {
            return None;
        }
        let top = real_path(Path::new(&git(&here, "--show-toplevel")?)).ok()?;
        let inside = here.strip_prefix(&top).ok()?;
        Some(common.parent()?.join(inside))
    };
    resolve().unwrap_or_else(|| dir.to_path_buf())
}

/// What the files alone say about the repository a folder is in.
pub(crate) enum Repo {
    /// In a repository's main checkout, whose `.git` folder this is.
    Main(PathBuf),
    /// In no repository.
    Outside,
    /// Anything less ordinary (a linked worktree, a submodule, a bare repository): ask git.
    AskGit,
}

/// Looks for `here`'s repository (`here` is a real path) without running git. hived asks on
/// nearly every request, and starting a program takes tens of milliseconds on Windows, so only
/// what isn't plain from the files is left to git. Nothing is remembered between calls: a
/// repository made, moved or removed meanwhile is seen by the next one.
pub(crate) fn look_for_repo(here: &Path) -> Repo {
    let moved_by_env = std::env::vars_os().any(|(k, v)| {
        let k = k.to_string_lossy().to_ascii_uppercase();
        match k.as_str() {
            "GIT_DIR"
            | "GIT_WORK_TREE"
            | "GIT_COMMON_DIR"
            | "GIT_CEILING_DIRECTORIES"
            | "GIT_CONFIG_PARAMETERS" => true,
            k if k.starts_with("GIT_CONFIG_KEY_") => moves_work_tree(&v.to_string_lossy()),
            _ => false,
        }
    });
    if moved_by_env {
        return Repo::AskGit;
    }
    look_at_files(here)
}

/// [`look_for_repo`] when nothing in the environment changes git's answer.
fn look_at_files(here: &Path) -> Repo {
    let in_git_dir = here
        .components()
        .any(|c| c.as_os_str().eq_ignore_ascii_case(".git"));
    if in_git_dir {
        return Repo::AskGit;
    }
    for top in here.ancestors() {
        // Could itself be a bare repository.
        if top.join("HEAD").exists() && top.join("objects").exists() {
            return Repo::AskGit;
        }
        let git = top.join(".git");
        match std::fs::symlink_metadata(&git) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Ok(meta) if meta.is_dir() => {}
            _ => return Repo::AskGit,
        }
        let ordinary = git.join("HEAD").is_file()
            && git.join("objects").is_dir()
            && git.join("refs").is_dir()
            && !git.join("commondir").exists()
            && std::fs::read_to_string(git.join("config")).is_ok_and(|c| {
                !c.lines().any(|l| {
                    let l = l.to_ascii_lowercase().replace([' ', '\t'], "");
                    l != "bare=false" && moves_work_tree(&l)
                })
            });
        return if ordinary {
            Repo::Main(git)
        } else {
            Repo::AskGit
        };
    }
    Repo::Outside
}

/// Whether a line or key of git's config could put the work tree somewhere else.
fn moves_work_tree(config: &str) -> bool {
    let c = config.to_ascii_lowercase();
    ["worktree", "bare", "include"]
        .iter()
        .any(|w| c.contains(w))
}

/// Whether `dir` is in a linked worktree: its main checkout's same folder is somewhere else.
/// `false` outside git.
pub fn in_linked_worktree(dir: &Path) -> bool {
    let main = main_checkout(dir);
    main != dir && real_path(&main).ok() != real_path(dir).ok()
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
    // Some Windows editors start a file with a byte order mark.
    for line in config.trim_start_matches('\u{feff}').lines() {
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

    #[test]
    fn scratch_rule_matches_the_hook_script() {
        let yes = |p: &str| is_scratch_with(Path::new(p), None);
        assert!(yes("/tmp/x"));
        assert!(yes("/tmp"));
        assert!(yes("/private/tmp/x/y"));
        assert!(yes("/var/folders/ab/cd/T/proj"));
        assert!(yes("/private/var/folders/ab/T/proj"));
        assert!(yes("/var/tmp/p"));
        assert!(yes("/private/var/tmp/p"));
        assert!(yes("/home/me/scratchpad/p"));
        assert!(yes("/home/me/scratchpad"));
        assert!(!yes("/tmpfoo/x"));
        assert!(!yes("/home/me/tmp/x"));
        assert!(!yes("/home/me/scratchpads/x"));
        assert!(!yes("/Users/me/Projects/hive"));
        assert!(!yes("/"));
        // $TMPDIR counts, but an empty or root one doesn't.
        assert!(is_scratch_with(
            Path::new("/data/t/p"),
            Some(Path::new("/data/t"))
        ));
        assert!(!is_scratch_with(
            Path::new("/data/p"),
            Some(Path::new("/data/t"))
        ));
        assert!(!is_scratch_with(Path::new("/data/p"), Some(Path::new("/"))));
        assert!(!is_scratch_with(Path::new("/data/p"), Some(Path::new(""))));
    }

    #[test]
    fn real_temp_folder_is_scratch() {
        assert!(is_scratch(&std::env::temp_dir()));
        let tmp = std::env::temp_dir().join(format!("hived-scratch-{}", std::process::id()));
        std::fs::create_dir_all(&tmp).unwrap();
        assert!(is_scratch(&tmp));
        std::fs::remove_dir_all(&tmp).unwrap();
    }

    #[test]
    fn live_db_is_unset_or_the_home_one() {
        let os = |s: &str| Some(OsString::from(s));
        let home = std::env::temp_dir().join(format!("hived-home-{}", std::process::id()));
        std::fs::create_dir_all(&home).unwrap();
        let h = Some(home.clone().into_os_string());
        let live = home.join(".hive/hive.db");
        assert!(uses_live_db_with(None, h.clone()));
        assert!(uses_live_db_with(
            Some(live.clone().into_os_string()),
            h.clone()
        ));
        // Written differently (a `..` through a missing folder is not resolved, a `.` is).
        assert!(uses_live_db_with(
            Some(home.join("./.hive/hive.db").into_os_string()),
            h.clone()
        ));
        assert!(!uses_live_db_with(os("/tmp/other.db"), h.clone()));
        assert!(!uses_live_db_with(
            Some(home.join("hive.db").into_os_string()),
            h
        ));
        assert!(!uses_live_db_with(os("/tmp/other.db"), None));
        std::fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn live_db_through_dot_dot_in_a_missing_folder() {
        let home = std::env::temp_dir().join(format!("hived-livedb-dotdot-{}", std::process::id()));
        let via = home.join(".hive/nope/../hive.db");
        assert!(uses_live_db_with(Some(via.into()), Some(home.into())));
    }

    /// What git itself says, as `main_checkout` works it out when the files don't settle it.
    fn git_says(dir: &Path) -> PathBuf {
        let resolve = || -> Option<PathBuf> {
            let here = real_path(dir).ok()?;
            let common = real_path(&here.join(git(&here, "--git-common-dir")?)).ok()?;
            if common.file_name()? != ".git" {
                return None;
            }
            let top = real_path(Path::new(&git(&here, "--show-toplevel")?)).ok()?;
            Some(common.parent()?.join(here.strip_prefix(&top).ok()?))
        };
        resolve().unwrap_or_else(|| dir.to_path_buf())
    }

    #[test]
    fn reading_the_files_gives_gits_own_answer_for_every_kind_of_folder() {
        let base = real_path(&std::env::temp_dir())
            .unwrap()
            .join(format!("hived-look-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("none/deep")).unwrap();
        let run = |dir: &Path, args: &[&str]| {
            let out = Command::new("git")
                .args(["-c", "user.name=t", "-c", "user.email=t@example.test"])
                .args(args)
                .current_dir(dir)
                .output()
                .unwrap();
            assert!(out.status.success(), "{args:?}: {out:?}");
        };
        let repo = |name: &str| {
            let d = base.join(name);
            std::fs::create_dir_all(d.join("sub/deep")).unwrap();
            run(&d, &["init", "-q", "-b", "main"]);
            run(&d, &["commit", "-q", "--allow-empty", "-m", "one"]);
            d
        };
        let plain = repo("plain");
        run(&plain, &["worktree", "add", "-q", "../linked", "-b", "t1"]);
        run(&plain, &["worktree", "add", "-q", "inside", "-b", "t2"]);
        std::fs::create_dir_all(base.join("linked/sub")).unwrap();
        // A repository in another one's folder, a broken `.git`, and one that says nothing true.
        run(&plain.join("sub"), &["init", "-q", "nested"]);
        std::fs::create_dir_all(plain.join("sub/empty/.git")).unwrap();
        std::fs::create_dir_all(plain.join("sub/file")).unwrap();
        std::fs::write(plain.join("sub/file/.git"), "gitdir: nowhere").unwrap();
        run(&base, &["init", "-q", "--bare", "bare.git"]);
        run(
            &base,
            &["init", "-q", "--separate-git-dir", "kept", "apart"],
        );
        let moved = repo("moved");
        let to = base.join("none").to_string_lossy().replace('\\', "/");
        run(&moved, &["config", "core.worktree", &to]);
        let was_bare = repo("was-bare");
        run(&was_bare, &["config", "core.bare", "true"]);
        let includes = repo("includes");
        run(&includes, &["config", "include.path", "more"]);
        std::fs::write(
            includes.join(".git/more"),
            format!("[core]\n\tworktree = {to}\n"),
        )
        .unwrap();

        // The files alone: a session's environment may have git settings, as the desktop app's
        // worktree sessions do (GIT_CEILING_DIRECTORIES), and then git is always asked.
        let settled = |d: &Path| !matches!(look_at_files(d), Repo::AskGit);
        for (dir, by_files) in [
            ("none", true),
            ("none/deep", true),
            ("plain", true),
            ("plain/sub/deep", true),
            ("plain/sub/nested", true),
            ("linked", false),
            ("linked/sub", false),
            ("plain/inside", false),
            ("plain/.git", false),
            ("plain/sub/empty", false),
            ("plain/sub/file", false),
            ("bare.git", false),
            ("bare.git/refs", false),
            ("apart", false),
            ("moved", false),
            ("moved/sub", false),
            ("was-bare", false),
            ("includes", false),
            ("missing", true),
        ] {
            let d = base.join(dir);
            assert_eq!(main_checkout(&d), git_says(&d), "{dir}");
            assert_eq!(settled(&d), by_files, "{dir}");
        }
        // Nothing is remembered: a folder that becomes a repository is one at the next look.
        let later = base.join("none/deep");
        run(&later, &["init", "-q"]);
        assert!(matches!(look_at_files(&later), Repo::Main(g) if g == later.join(".git")));
        std::fs::remove_dir_all(&base).unwrap();
    }
}
