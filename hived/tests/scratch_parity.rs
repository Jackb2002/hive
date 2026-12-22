//! `hived::mcp::project::is_scratch` must agree with `hive_is_scratch` in `scripts/events.sh`
//! on the same paths, under the same temp folder variable (`%TEMP%` for Rust on Windows). Bash runs in one process for all paths; the Rust
//! side is checked in-process, and once more in a child run of this test binary with a
//! different $TMPDIR (the Rust side reads the environment, so the child is the only way to vary it
//! without `set_var`). Nothing is written outside the system temp folder, and nothing under the repo.

mod support;

use hived::mcp::project::is_scratch;
use std::path::{Path, PathBuf};
use std::process::Command;

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .to_path_buf()
}

/// The bash the hook scripts run in. On Windows that is Git's, not the WSL one in System32 that
/// `Command::new("bash")` would find first: the one next to the `git` on PATH.
fn bash() -> Command {
    if !cfg!(windows) {
        return Command::new("bash");
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    let git = std::env::split_paths(&path)
        .map(|d| d.join("git.exe"))
        .find(|g| g.is_file())
        .expect("git on PATH");
    let found = git
        .ancestors()
        .skip(1)
        .take(3)
        .map(|d| d.join("bin").join("bash.exe"))
        .find(|b| b.is_file())
        .expect("Git's bash.exe");
    Command::new(found)
}

/// The variable naming the temp folder, as `is_scratch` reads it. The hook script reads
/// `$TMPDIR` on every system.
const TMP_VAR: &str = if cfg!(windows) { "TEMP" } else { "TMPDIR" };

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> TempDir {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("hived-{tag}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        TempDir(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        support::unlink_dir(&self.0.join("link_out"));
        support::unlink_dir(&self.0.join("dest_alias"));
        support::unlink_dir(&self.0.join("dangling"));
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The paths both sides judge. Links live in a temp folder, so they are removed by Drop.
fn paths(tmp: &Path) -> Vec<String> {
    let dest = tmp.join("dest");
    std::fs::create_dir_all(dest.join("proj")).unwrap();
    // Out of the temp folder: the literal path is under it, the resolved one is not.
    let outside = Path::new(env!("CARGO_TARGET_TMPDIR"));
    support::link_dir(outside, &tmp.join("link_out"));
    // Into the temp folder, reached through a name that is not under it.
    support::link_dir(&dest, &tmp.join("dest_alias"));
    // Dangling: resolves nowhere, so the literal path is what counts. (A junction can't be made
    // to nothing, so on Windows there is no such path.)
    #[cfg(unix)]
    std::os::unix::fs::symlink("/Users/nobody/gone", tmp.join("dangling")).unwrap();
    let t = tmp.display().to_string();
    let mut v: Vec<String> = [
        "/tmp",
        "/tmp/",
        "/tmp//",
        "/tmp/x",
        "/tmp/x/",
        "/private/tmp/x",
        "/tmpfoo",
        "/tmpfoo/x",
        "/var/folders",
        "/var/folders/ab/T/p",
        "/var/foldersx/p",
        "/var/tmp/p",
        "/var/tmpx/p",
        "/private/var/tmp",
        "/tmp/../Users/x",
        "/private/tmp/../../Users/x",
        "/tmp/does/not/exist",
        "/",
        "",
        ".",
        "..",
        "/Users/nobody/Projects/hive",
        "/Users/nobody/tmp/x",
        "/home/u/scratchpad",
        "/home/u/scratchpad/",
        "/home/u/scratchpad/p",
        "/home/u/scratchpadx/p",
        "/home/u/myscratchpad/p",
        "/home/u/scratchpads/p",
        "/scratchpad/root",
        "/scratchpad",
        "scratchpad/rel",
        "/nonexistent/deep/path",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    if cfg!(windows) {
        // Git Bash's `cd` follows none of these the way Windows does (`/tmp/..`), takes `""` and
        // `.` as the folder it is in, and can't stand in a folder that doesn't exist.
        v.retain(|p| p.starts_with('/') && !p.contains("..") && p != "/");
        v.push(format!(r"{t}\proj"));
        v.push(t.replace('\\', "/"));
        std::fs::create_dir_all(tmp.join(r"real\scratchpad\p")).unwrap();
        v.push(repo().display().to_string());
        v.push(outside.display().to_string());
    }
    v.push(format!("{t}/proj"));
    v.push(format!("{t}/proj/"));
    v.push(t.clone());
    v.push(format!("{t}/link_out"));
    v.push(format!("{t}/link_out/"));
    v.push(format!("{t}/dest_alias/proj"));
    v.push(format!("{t}/dangling"));
    v.push(format!("{t}/héllo wörld/p"));
    // Longer than Windows lets one argument list be.
    if cfg!(unix) {
        v.push(format!("/tmp/{}", "a/".repeat(3000)));
        v.push(format!("/Users/nobody/{}", "a/".repeat(3000)));
    }
    v
}

/// The bash verdict for each path, run with `TMPDIR` as given (inherited, or unset when `None`).
fn bash_verdicts(paths: &[String], tmpdir: Option<&Path>) -> Vec<bool> {
    let script = repo().join("scripts/events.sh");
    let mut cmd = bash();
    cmd.arg("-c")
        .arg(r#"source "$1"; shift; for p in "$@"; do if hive_is_scratch "$p"; then echo yes; else echo no; fi; done"#)
        .arg("bash")
        .arg(&script)
        .args(paths)
        // The cwd is the crate, not the temp folder, so `cd ""` (a no-op in bash) judges
        // the same thing Rust does.
        .current_dir(env!("CARGO_MANIFEST_DIR"));
    match tmpdir {
        Some(t) => cmd.env("TMPDIR", t),
        None => cmd.env_remove("TMPDIR"),
    };
    let out = cmd.output().expect("run bash");
    assert!(
        out.status.success(),
        "bash failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = String::from_utf8(out.stdout).unwrap();
    let verdicts: Vec<bool> = text.lines().map(|l| l == "yes").collect();
    assert_eq!(verdicts.len(), paths.len(), "bash printed a line per path");
    verdicts
}

fn mismatches(paths: &[String], bash: &[bool], rust: &[bool]) -> Vec<String> {
    paths
        .iter()
        .zip(bash.iter().zip(rust))
        .filter(|(_, (b, r))| b != r)
        .map(|(p, (b, r))| {
            let shown = if p.len() > 80 { &p[..80] } else { p };
            format!("{shown:?}: bash={b} rust={r}")
        })
        .collect()
}

#[test]
fn is_scratch_agrees_with_hive_is_scratch() {
    let tmp = TempDir::new("parity");
    let list = paths(&tmp.0);
    let bash = bash_verdicts(&list, None);
    let rust: Vec<bool> = list.iter().map(|p| is_scratch(Path::new(p))).collect();
    let bad = mismatches(&list, &bash, &rust);
    assert!(
        bad.is_empty(),
        "rust and bash disagree:\n{}",
        bad.join("\n")
    );
}

/// A child run of this binary: judges the paths listed in `SCRATCH_PARITY_PATHS` (one per line)
/// and prints one `VERDICT yes|no` line each. Does nothing unless that variable is set.
#[test]
fn child_verdicts() {
    let Ok(file) = std::env::var("SCRATCH_PARITY_PATHS") else {
        return;
    };
    let text = std::fs::read_to_string(file).unwrap();
    for p in text.lines() {
        let v = if is_scratch(Path::new(p)) {
            "yes"
        } else {
            "no"
        };
        println!("VERDICT {v}");
    }
}

#[test]
fn is_scratch_agrees_with_hive_is_scratch_under_another_tmpdir() {
    // A real folder outside the temp folder: the repo's build folder, read only.
    let custom = repo().join("hived/target");
    let list = vec![
        format!("{}/x", custom.display()),
        format!("{}/", custom.display()),
        format!("{}", custom.display()),
        format!("{}x/p", custom.display()),
        format!("{}", repo().display()),
        "/tmp/x".to_string(),
    ];
    let bash = bash_verdicts(&list, Some(&custom));

    let tmp = TempDir::new("parity-child");
    let listing = tmp.0.join("paths.txt");
    std::fs::write(&listing, list.join("\n")).unwrap();
    let out = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "child_verdicts",
            "--nocapture",
            "--test-threads=1",
        ])
        .env("SCRATCH_PARITY_PATHS", &listing)
        .env(TMP_VAR, &custom)
        .output()
        .expect("run child");
    assert!(out.status.success(), "child failed");
    let rust: Vec<bool> = String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        // The harness may print its "test ... " line on the same line as the first verdict.
        .filter_map(|l| l.find("VERDICT ").map(|i| &l[i + "VERDICT ".len()..]))
        .map(|v| v == "yes")
        .collect();
    assert_eq!(rust.len(), list.len(), "child printed a verdict per path");
    let bad = mismatches(&list, &bash, &rust);
    assert!(
        bad.is_empty(),
        "rust and bash disagree:\n{}",
        bad.join("\n")
    );
}
