//! T25: `skills/merge/renumber-migrations.sh` on scratch git repos in temp folders: a taken
//! number is renumbered and its references follow, main's migrations are never touched.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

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

/// A repo on `main` under a temp folder whose path has a space.
struct Repo {
    dir: PathBuf,
    root: PathBuf,
}

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Repo {
    fn new(tag: &str) -> Repo {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "hived-renumber {tag}-{}-{nanos}",
            std::process::id()
        ));
        let root = dir.join("my repo");
        std::fs::create_dir_all(&root).unwrap();
        let repo = Repo { dir, root };
        repo.git(&["init", "-q"]);
        repo.git(&["symbolic-ref", "HEAD", "refs/heads/main"]);
        for (k, v) in [
            ("user.name", "t"),
            ("user.email", "t@example.test"),
            ("core.autocrlf", "false"),
        ] {
            repo.git(&["config", k, v]);
        }
        repo
    }

    fn git(&self, args: &[&str]) -> String {
        let out = Command::new("git")
            .arg("-C")
            .arg(&self.root)
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    }

    fn write(&self, path: &str, text: &str) {
        let p = self.root.join(path);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    fn read(&self, path: &str) -> String {
        std::fs::read_to_string(self.root.join(path)).unwrap()
    }

    fn commit(&self, files: &[(&str, &str)]) {
        for (path, text) in files {
            self.write(path, text);
        }
        self.git(&["add", "-A"]);
        self.git(&["commit", "-qm", "work"]);
    }

    fn files(&self, folder: &str) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(self.root.join(folder))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    /// The script, run from outside the repo with `-C`.
    fn run(&self, args: &[&str]) -> Output {
        let script = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../skills/merge/renumber-migrations.sh")
            .to_string_lossy()
            .replace('\\', "/");
        bash()
            .arg(script)
            .arg("-C")
            .arg(self.root.to_string_lossy().replace('\\', "/"))
            .args(args)
            .current_dir(std::env::temp_dir())
            .output()
            .expect("run bash")
    }

    fn ok(&self, args: &[&str]) -> String {
        let out = self.run(args);
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        assert!(
            out.status.success(),
            "{text}{}",
            String::from_utf8_lossy(&out.stderr)
        );
        text
    }
}

const M: &str = "db dir/migrations";

/// `main` with 0001; a branch adding the given migrations; then `main` takes 0002.
fn collided(tag: &str, adds: &[(&str, &str)]) -> Repo {
    let r = Repo::new(tag);
    r.commit(&[("db dir/migrations/0001_init.sql", "create table a;\n")]);
    r.git(&["checkout", "-qb", "branch"]);
    r.commit(adds);
    r.git(&["checkout", "-q", "main"]);
    r.commit(&[("db dir/migrations/0002_main.sql", "create table main;\n")]);
    r.git(&["checkout", "-q", "branch"]);
    r
}

#[test]
fn a_taken_number_is_renumbered_and_references_follow() {
    let r = collided(
        "one",
        &[
            ("db dir/migrations/0002_mine.sql", "create table mine;\n"),
            (
                "src/db list.rs",
                "include_str!(\"../db dir/migrations/0002_mine.sql\"),\r\n\
                 // 0002_mine, not 0002_mine_old or 20002_x\r\n// schema version 0002 adds mine\r\n",
            ),
        ],
    );
    r.git(&["rebase", "-q", "main"]);
    let main_before = r.git(&["rev-parse", "main"]);
    let out = r.ok(&[]);
    assert!(
        out.contains(&format!("renamed {M}/0002_mine.sql -> {M}/0003_mine.sql")),
        "{out}"
    );
    assert!(out.contains("updated src/db list.rs"), "{out}");
    assert_eq!(
        r.files(M),
        ["0001_init.sql", "0002_main.sql", "0003_mine.sql"]
    );
    assert_eq!(
        r.read("src/db list.rs"),
        "include_str!(\"../db dir/migrations/0003_mine.sql\"),\r\n\
         // 0003_mine, not 0002_mine_old or 20002_x\r\n// schema version 0002 adds mine\r\n"
    );
    // The bare number is left for a person, with its place.
    assert!(
        out.contains("check: src/db list.rs:3: // schema version 0002 adds mine"),
        "{out}"
    );
    // Staged, not committed; main's files and the branch ref of main are as they were.
    let status = r.git(&["status", "--porcelain"]);
    assert!(status.lines().all(|l| !l.starts_with(' ')), "{status}");
    assert!(!status.contains("0002_main") && !status.contains("0001_init"));
    assert_eq!(r.git(&["rev-parse", "main"]), main_before);
    assert_eq!(
        r.read("db dir/migrations/0002_main.sql"),
        "create table main;\n"
    );
}

#[test]
fn several_new_ones_keep_their_order_after_mains_highest() {
    let r = collided(
        "many",
        &[
            ("db dir/migrations/0002_first.sql", "1;\n"),
            ("db dir/migrations/0003_second.up.sql", "2;\n"),
            ("db dir/migrations/0003_second.down.sql", "-2;\n"),
            (
                "list.txt",
                "0002_first 0003_second.up.sql 0003_second.down.sql\n0002_first,0002_first\n",
            ),
        ],
    );
    r.git(&["rebase", "-q", "main"]);
    r.ok(&["main"]);
    assert_eq!(
        r.files(M),
        [
            "0001_init.sql",
            "0002_main.sql",
            "0003_first.sql",
            "0004_second.down.sql",
            "0004_second.up.sql",
        ]
    );
    assert_eq!(r.read("db dir/migrations/0003_first.sql"), "1;\n");
    assert_eq!(r.read("db dir/migrations/0004_second.up.sql"), "2;\n");
    assert_eq!(
        r.read("list.txt"),
        "0003_first 0004_second.up.sql 0004_second.down.sql\n0003_first,0003_first\n"
    );
}

#[test]
fn a_name_that_becomes_another_new_files_old_one_does_not_chain() {
    let r = collided(
        "chain",
        &[
            ("db dir/migrations/0002_step.sql", "1;\n"),
            ("db dir/migrations/0003_step.sql", "2;\n"),
            ("list.txt", "0002_step.sql then 0003_step.sql\n"),
        ],
    );
    r.git(&["rebase", "-q", "main"]);
    r.ok(&[]);
    assert_eq!(r.read("db dir/migrations/0003_step.sql"), "1;\n");
    assert_eq!(r.read("db dir/migrations/0004_step.sql"), "2;\n");
    assert_eq!(r.read("list.txt"), "0003_step.sql then 0004_step.sql\n");
}

#[test]
fn a_free_number_is_left_alone() {
    let r = collided(
        "free",
        &[
            ("db dir/migrations/0007_later.sql", "7;\n"),
            ("a.txt", "x\n"),
        ],
    );
    r.git(&["rebase", "-q", "main"]);
    let head = r.git(&["rev-parse", "HEAD"]);
    assert_eq!(r.ok(&["--check"]), "no migration number is taken\n");
    assert_eq!(r.ok(&[]), "no migration number is taken\n");
    assert_eq!(r.git(&["rev-parse", "HEAD"]), head);
    assert_eq!(r.git(&["status", "--porcelain"]), "");
}

#[test]
fn a_branch_with_no_migrations_has_nothing_to_do() {
    let r = collided("none", &[("src/lib.rs", "fn x() {}\n")]);
    assert_eq!(r.ok(&[]), "no new migrations\n");
    assert_eq!(r.git(&["status", "--porcelain"]), "");
}

#[test]
fn check_reports_a_taken_number_before_any_rebase() {
    let r = collided("check", &[("db dir/migrations/0002_mine.sql", "2;\n")]);
    let out = r.run(&["--check"]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        format!("taken {M}/0002_mine.sql\n")
    );
    assert_eq!(r.git(&["status", "--porcelain"]), "");
}

#[test]
fn it_wont_run_over_uncommitted_work_or_without_its_base() {
    let r = collided("dirty", &[("db dir/migrations/0002_mine.sql", "2;\n")]);
    r.write("db dir/migrations/0002_mine.sql", "changed;\n");
    assert_eq!(r.run(&[]).status.code(), Some(2));
    assert_eq!(r.run(&["no-such-branch"]).status.code(), Some(2));
}
