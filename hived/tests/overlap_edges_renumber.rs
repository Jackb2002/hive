//! T25 edge cases for `skills/merge/renumber-migrations.sh` on scratch git repos in temp
//! folders: several folders, names that are prefixes of one another, number widths, non-ASCII
//! and spaced paths, collisions inside the branch, running twice, a base called `master`, linked
//! worktrees, and failures part-way. `overlap_renumber.rs` has the basic cases.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// The bash the hook scripts run in. On Windows that is Git's, not the WSL one in System32.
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
    /// A repo whose default branch is `base`, under a temp folder with a space in its path.
    fn named(tag: &str, base: &str) -> Repo {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "hived-renumber-edges {tag}-{}-{nanos}",
            std::process::id()
        ));
        let root = dir.join("my repo");
        std::fs::create_dir_all(&root).unwrap();
        let repo = Repo { dir, root };
        repo.git(&["init", "-q"]);
        // Written straight to the files: four git processes fewer per repo, slow on Windows.
        let git_dir = repo.root.join(".git");
        std::fs::write(git_dir.join("HEAD"), format!("ref: refs/heads/{base}\n")).unwrap();
        let config = git_dir.join("config");
        let mut text = std::fs::read_to_string(&config).unwrap();
        text.push_str("[user]\n\tname = t\n\temail = t@example.test\n[core]\n\tautocrlf = false\n");
        std::fs::write(&config, text).unwrap();
        repo
    }

    fn new(tag: &str) -> Repo {
        Repo::named(tag, "main")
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

    fn script() -> String {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../skills/merge/renumber-migrations.sh")
            .to_string_lossy()
            .replace('\\', "/")
    }

    /// The script, run from outside the repo with `-C`, with extra environment.
    fn run_with(&self, args: &[&str], env: &[(&str, &str)]) -> Output {
        let mut cmd = bash();
        cmd.arg(Self::script())
            .arg("-C")
            .arg(self.root.to_string_lossy().replace('\\', "/"))
            .args(args)
            .current_dir(std::env::temp_dir());
        for (k, v) in env {
            cmd.env(k, v);
        }
        cmd.output().expect("run bash")
    }

    fn run(&self, args: &[&str]) -> Output {
        self.run_with(args, &[])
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

/// `base` with 0001 and 0002_main; a branch adding `adds` on top of 0001 (so 0002 is taken
/// on base once the branch is rebased). The repo is left on the branch.
fn collided_on(base: &str, tag: &str, adds: &[(&str, &str)]) -> Repo {
    let r = Repo::named(tag, base);
    r.commit(&[("db dir/migrations/0001_init.sql", "create table a;\n")]);
    r.git(&["checkout", "-qb", "branch"]);
    r.commit(adds);
    r.git(&["checkout", "-q", base]);
    r.commit(&[("db dir/migrations/0002_main.sql", "create table main;\n")]);
    r.git(&["checkout", "-q", "branch"]);
    r
}

fn collided(tag: &str, adds: &[(&str, &str)]) -> Repo {
    collided_on("main", tag, adds)
}

// ---- several folders and what they reference --------------------------------------------

#[test]
fn only_the_folder_whose_number_is_taken_is_renumbered() {
    let r = Repo::new("folders");
    r.commit(&[
        ("a dir/migrations/0001_init.sql", "1;\n"),
        ("a dir/migrations/0002_main.sql", "2;\n"),
        ("b dir/migrations/0001_init.sql", "1;\n"),
    ]);
    r.git(&["checkout", "-qb", "branch"]);
    r.commit(&[
        ("a dir/migrations/0002_mine.sql", "mine;\n"),
        ("b dir/migrations/0002_other.sql", "other;\n"),
        (
            "src/use.rs",
            "const A: &str = \"a dir/migrations/0002_mine.sql\";\n",
        ),
    ]);
    r.git(&["checkout", "-q", "main"]);
    r.commit(&[("c.txt", "main moves on\n")]);
    r.git(&["checkout", "-q", "branch"]);
    r.git(&["rebase", "-q", "main"]);
    let out = r.ok(&[]);
    assert!(
        out.contains("renamed a dir/migrations/0002_mine.sql -> a dir/migrations/0003_mine.sql"),
        "{out}"
    );
    assert!(!out.contains("b dir"), "{out}");
    assert_eq!(
        r.files("b dir/migrations"),
        ["0001_init.sql", "0002_other.sql"]
    );
    assert_eq!(
        r.read("src/use.rs"),
        "const A: &str = \"a dir/migrations/0003_mine.sql\";\n"
    );
}

#[test]
fn names_that_are_prefixes_of_one_another_are_renamed_on_their_own() {
    let r = collided(
        "prefix",
        &[
            ("db dir/migrations/0002_mine.sql", "1;\n"),
            ("db dir/migrations/0003_mine2.sql", "2;\n"),
            (
                "list.txt",
                "0003_mine2.sql then 0002_mine.sql, 0002_mine-old and 0002_mine_x and \
                 0003_mine2_x and 0002_mine2\n",
            ),
        ],
    );
    r.git(&["rebase", "-q", "main"]);
    r.ok(&[]);
    assert_eq!(
        r.files(M),
        [
            "0001_init.sql",
            "0002_main.sql",
            "0003_mine.sql",
            "0004_mine2.sql"
        ]
    );
    assert_eq!(
        r.read("list.txt"),
        "0004_mine2.sql then 0003_mine.sql, 0002_mine-old and 0002_mine_x and \
         0003_mine2_x and 0002_mine2\n"
    );
}

#[test]
fn a_base_name_that_has_the_old_name_as_a_prefix_is_left_alone() {
    let r = collided(
        "base-prefix",
        &[
            ("db dir/migrations/0002_mine.sql", "1;\n"),
            ("list.txt", "0003_mine_extra.sql and 0002_mine.sql\n"),
        ],
    );
    // Main takes 0003 under a longer name: the branch's 0002_mine becomes 0004.
    r.git(&["checkout", "-q", "main"]);
    r.commit(&[("db dir/migrations/0003_mine_extra.sql", "base's own;\n")]);
    r.git(&["checkout", "-q", "branch"]);
    r.git(&["rebase", "-q", "main"]);
    r.ok(&[]);
    assert_eq!(
        r.read("list.txt"),
        "0003_mine_extra.sql and 0004_mine.sql\n"
    );
}

#[test]
fn a_base_file_that_mentions_the_old_name_is_not_rewritten() {
    let r = Repo::new("base-mentions");
    r.commit(&[
        ("db dir/migrations/0001_init.sql", "1;\n"),
        ("NOTES.md", "the branch will add 0002_mine.sql\n"),
    ]);
    r.git(&["checkout", "-qb", "branch"]);
    r.commit(&[("db dir/migrations/0002_mine.sql", "2;\n")]);
    r.git(&["checkout", "-q", "main"]);
    r.commit(&[("db dir/migrations/0002_main.sql", "main;\n")]);
    r.git(&["checkout", "-q", "branch"]);
    r.git(&["rebase", "-q", "main"]);
    r.ok(&[]);
    assert_eq!(r.read("NOTES.md"), "the branch will add 0002_mine.sql\n");
    assert_eq!(r.git(&["status", "--porcelain", "--", "NOTES.md"]), "");
}

#[test]
fn a_reference_is_not_matched_inside_a_longer_number() {
    let r = collided(
        "boundary",
        &[
            ("db dir/migrations/0002_mine.sql", "1;\n"),
            (
                "list.txt",
                "10002_mine.sql and x0002_mine.sql and 0002_mine.sql\n",
            ),
        ],
    );
    r.git(&["rebase", "-q", "main"]);
    r.ok(&[]);
    assert_eq!(
        r.read("list.txt"),
        "10002_mine.sql and x0002_mine.sql and 0003_mine.sql\n"
    );
}

// ---- widths ----------------------------------------------------------------------------

#[test]
fn a_number_keeps_the_width_the_branch_wrote() {
    for (added, renamed) in [
        ("2_short.sql", "3_short.sql"),
        ("02_two.sql", "03_two.sql"),
        ("00002_five.sql", "00003_five.sql"),
        (
            "000000000000000002_eighteen.sql",
            "000000000000000003_eighteen.sql",
        ),
    ] {
        let path = format!("db dir/migrations/{added}");
        let r = collided(
            "width",
            &[(path.as_str(), "w;\n"), ("list.txt", &format!("{added}\n"))],
        );
        r.git(&["rebase", "-q", "main"]);
        let out = r.ok(&[]);
        let new = format!("db dir/migrations/{renamed}");
        assert!(out.contains(&format!("-> {new}")), "{added}: {out}");
        assert_eq!(r.read("list.txt"), format!("{renamed}\n"), "{added}");
    }
}

#[test]
fn a_width_that_grows_past_its_digits_is_not_cut() {
    let r = Repo::new("grow");
    r.commit(&[
        ("db dir/migrations/0001_init.sql", "1;\n"),
        ("db dir/migrations/0099_main.sql", "99;\n"),
    ]);
    r.git(&["checkout", "-qb", "branch"]);
    r.commit(&[("db dir/migrations/0099_next.sql", "100;\n")]);
    r.git(&["checkout", "-q", "main"]);
    r.git(&["checkout", "-q", "branch"]);
    r.git(&["rebase", "-q", "main"]);
    r.ok(&[]);
    assert_eq!(
        r.files(M),
        ["0001_init.sql", "0099_main.sql", "0100_next.sql"]
    );
}

// ---- names: spaces, non-ASCII, punctuation ---------------------------------------------

#[test]
fn non_ascii_folders_and_names_are_renumbered_and_referenced() {
    let r = collided(
        "non-ascii",
        &[
            ("db dir/migrations/0002_café.sql", "1;\n"),
            (
                "src/récit.rs",
                "const M: &str = \"db dir/migrations/0002_café.sql\"; // 0002_café.sql\n",
            ),
        ],
    );
    r.git(&["rebase", "-q", "main"]);
    let out = r.ok(&[]);
    assert!(out.contains("0003_café.sql"), "{out}");
    assert_eq!(
        r.read("src/récit.rs"),
        "const M: &str = \"db dir/migrations/0003_café.sql\"; // 0003_café.sql\n"
    );
}

#[test]
fn a_non_ascii_migration_folder_is_found() {
    let r = Repo::new("non-ascii-folder");
    r.commit(&[
        ("数据库/migrations/0001_init.sql", "1;\n"),
        ("数据库/migrations/0002_main.sql", "2;\n"),
    ]);
    r.git(&["checkout", "-qb", "branch"]);
    r.commit(&[("数据库/migrations/0002_mine.sql", "m;\n")]);
    r.git(&["checkout", "-q", "main"]);
    r.git(&["checkout", "-q", "branch"]);
    r.git(&["rebase", "-q", "main"]);
    r.ok(&[]);
    assert!(
        r.files("数据库/migrations")
            .contains(&"0003_mine.sql".to_string())
    );
}

#[test]
fn names_with_spaces_and_punctuation_are_renumbered_and_referenced() {
    let r = collided(
        "punct",
        &[
            ("db dir/migrations/0002_my migration.up.sql", "u;\n"),
            ("db dir/migrations/0002_my migration.down.sql", "d;\n"),
            ("db dir/migrations/0002_a+b(1).sql", "p;\n"),
            (
                "list.txt",
                "0002_my migration.up.sql\n0002_my migration.down.sql\n0002_a+b(1).sql\n",
            ),
        ],
    );
    r.git(&["rebase", "-q", "main"]);
    r.ok(&[]);
    assert_eq!(
        r.read("list.txt"),
        "0003_my migration.up.sql\n0003_my migration.down.sql\n0003_a+b(1).sql\n"
    );
    assert!(r.files(M).contains(&"0003_a+b(1).sql".to_string()));
}

#[test]
fn a_folder_with_brackets_in_its_name_is_still_checked_against_main() {
    let r = Repo::new("brackets");
    r.commit(&[
        ("db[1]/migrations/0001_init.sql", "1;\n"),
        ("db[1]/migrations/0002_main.sql", "2;\n"),
    ]);
    r.git(&["checkout", "-qb", "branch"]);
    r.commit(&[("db[1]/migrations/0002_mine.sql", "m;\n")]);
    r.git(&["checkout", "-q", "main"]);
    r.git(&["checkout", "-q", "branch"]);
    r.git(&["rebase", "-q", "main"]);
    let out = r.run(&[]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("0003_mine.sql"),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
}

#[test]
fn a_migrations_folder_at_the_root_is_handled() {
    let r = Repo::new("root-folder");
    r.commit(&[
        ("migrations/0001_init.sql", "1;\n"),
        ("migrations/0002_main.sql", "2;\n"),
    ]);
    r.git(&["checkout", "-qb", "branch"]);
    r.commit(&[("migrations/0002_mine.sql", "m;\n")]);
    r.git(&["checkout", "-q", "main"]);
    r.git(&["checkout", "-q", "branch"]);
    r.git(&["rebase", "-q", "main"]);
    r.ok(&[]);
    assert_eq!(
        r.files("migrations"),
        ["0001_init.sql", "0002_main.sql", "0003_mine.sql"]
    );
}

// ---- what is and isn't a migration -------------------------------------------------------

#[test]
fn files_that_only_look_like_migrations_are_left_alone() {
    let r = collided(
        "not-migrations",
        &[
            ("db dir/migrations/0002.sql", "no underscore;\n"),
            (
                "db dir/migrations/0000000000000000002_nineteen.sql",
                "19 digits;\n",
            ),
            ("other/0002_mine.sql", "not in a migrations folder;\n"),
            ("db dir/migrations/nested/0002_deep.sql", "deeper;\n"),
        ],
    );
    r.git(&["rebase", "-q", "main"]);
    assert_eq!(r.ok(&[]), "no new migrations\n");
    assert_eq!(r.git(&["status", "--porcelain"]), "");
}

#[test]
fn a_branch_that_removes_a_base_number_is_not_renumbered_into_it() {
    let r = Repo::new("removed");
    r.commit(&[
        ("db dir/migrations/0001_init.sql", "1;\n"),
        ("db dir/migrations/0002_main.sql", "2;\n"),
    ]);
    r.git(&["checkout", "-qb", "branch"]);
    r.git(&["rm", "-q", "db dir/migrations/0002_main.sql"]);
    r.commit(&[("db dir/migrations/0002_new.sql", "renamed in place;\n")]);
    r.git(&["checkout", "-q", "main"]);
    r.git(&["checkout", "-q", "branch"]);
    r.git(&["rebase", "-q", "main"]);
    let out = r.ok(&[]);
    assert!(
        out.contains("check:") && out.contains("not renumbered"),
        "{out}"
    );
    assert_eq!(r.files(M), ["0001_init.sql", "0002_new.sql"]);
}

#[test]
fn a_branch_whose_own_files_share_a_number_keeps_them_together() {
    // Files sharing a number (an up and a down) keep sharing one; two different names given
    // the same number by the branch keep it too, after main's highest.
    let r = collided(
        "own-share",
        &[
            ("db dir/migrations/0002_a.sql", "a;\n"),
            ("db dir/migrations/0002_b.sql", "b;\n"),
        ],
    );
    r.git(&["rebase", "-q", "main"]);
    r.ok(&[]);
    assert_eq!(
        r.files(M),
        ["0001_init.sql", "0002_main.sql", "0003_a.sql", "0003_b.sql"]
    );
}

#[test]
fn a_number_used_twice_by_the_branch_alone_is_not_a_clash() {
    // Main has no 0002. Files may share a number on purpose (an up and a down), so the
    // branch's own sharing isn't the script's to judge.
    let r = Repo::new("own-collision");
    r.commit(&[("db dir/migrations/0001_init.sql", "1;\n")]);
    r.git(&["checkout", "-qb", "branch"]);
    r.commit(&[
        ("db dir/migrations/0002_a.sql", "a;\n"),
        ("db dir/migrations/0002_b.sql", "b;\n"),
    ]);
    assert_eq!(r.ok(&["--check"]), "no migration number is taken\n");
    assert_eq!(r.ok(&[]), "no migration number is taken\n");
    assert_eq!(r.git(&["status", "--porcelain"]), "");
}

// ---- binary, unterminated, and CRLF references ----------------------------------------------

#[test]
fn a_binary_file_is_not_rewritten_and_a_text_file_keeps_its_missing_newline() {
    let r = collided(
        "binary",
        &[
            ("db dir/migrations/0002_mine.sql", "m;\n"),
            ("blob.bin", "0002_mine.sql\0\u{1}\u{2}"),
            ("tail.txt", "see 0002_mine.sql"),
        ],
    );
    let blob_before = std::fs::read(r.root.join("blob.bin")).unwrap();
    r.git(&["rebase", "-q", "main"]);
    r.ok(&[]);
    assert_eq!(std::fs::read(r.root.join("blob.bin")).unwrap(), blob_before);
    assert_eq!(r.read("tail.txt"), "see 0003_mine.sql");
}

// ---- running it again, and bases ----------------------------------------------------------

#[test]
fn running_twice_refuses_the_second_run_until_committed_then_finds_nothing() {
    let r = collided("twice", &[("db dir/migrations/0002_mine.sql", "m;\n")]);
    r.git(&["rebase", "-q", "main"]);
    r.ok(&[]);
    // The first run's renames are staged, not committed: a second run won't touch them.
    let second = r.run(&[]);
    assert_eq!(second.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&second.stderr).contains("uncommitted"),
        "{}",
        String::from_utf8_lossy(&second.stderr)
    );
    assert!(r.files(M).contains(&"0003_mine.sql".to_string()));
    r.git(&["commit", "-qam", "renumbered migrations after main"]);
    assert_eq!(r.ok(&[]), "no migration number is taken\n");
    assert_eq!(r.ok(&["--check"]), "no migration number is taken\n");
    assert_eq!(
        r.files(M),
        ["0001_init.sql", "0002_main.sql", "0003_mine.sql"]
    );
}

#[test]
fn a_base_called_master_works_when_named_and_not_by_default() {
    let r = collided_on(
        "master",
        "master",
        &[("db dir/migrations/0002_mine.sql", "m;\n")],
    );
    r.git(&["rebase", "-q", "master"]);
    let out = r.ok(&["master"]);
    assert!(out.contains("renamed"), "{out}");
    assert!(r.files(M).contains(&"0003_mine.sql".to_string()));

    // Without a name it looks for `main`, which this repo doesn't have: a clear refusal.
    let r = collided_on(
        "master",
        "master-default",
        &[("db dir/migrations/0002_mine.sql", "m;\n")],
    );
    r.git(&["rebase", "-q", "master"]);
    let out = r.run(&["--check"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("no commit main"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn a_linked_worktree_is_renumbered_and_main_is_left_alone() {
    let r = collided("worktree", &[("db dir/migrations/0002_mine.sql", "m;\n")]);
    r.git(&["checkout", "-q", "main"]);
    let wt = r.dir.join("wt folder");
    r.git(&["worktree", "add", "-q", &wt.to_string_lossy(), "branch"]);
    let main_before = r.git(&["rev-parse", "main"]);
    let run = bash()
        .arg(Repo::script())
        .arg("-C")
        .arg(wt.to_string_lossy().replace('\\', "/"))
        .arg("main")
        .current_dir(std::env::temp_dir())
        .output()
        .unwrap();
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    let staged = Command::new("git")
        .arg("-C")
        .arg(&wt)
        .args(["status", "--porcelain"])
        .output()
        .unwrap();
    let staged = String::from_utf8_lossy(&staged.stdout).into_owned();
    assert!(staged.contains("0003_mine.sql"), "{staged}");
    assert_eq!(r.git(&["rev-parse", "main"]), main_before);
    assert_eq!(r.git(&["status", "--porcelain"]), "");
    r.git(&["worktree", "remove", "--force", &wt.to_string_lossy()]);
}

#[test]
fn a_folder_inside_the_repo_names_the_repo_root_for_the_run() {
    let r = collided("subdir", &[("db dir/migrations/0002_mine.sql", "m;\n")]);
    r.git(&["rebase", "-q", "main"]);
    let sub = r.root.join("db dir").join("migrations");
    let run = bash()
        .arg(Repo::script())
        .arg("-C")
        .arg(sub.to_string_lossy().replace('\\', "/"))
        .current_dir(std::env::temp_dir())
        .output()
        .unwrap();
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert!(r.files(M).contains(&"0003_mine.sql".to_string()));
}

// ---- odd invocations and environments ----------------------------------------------------

#[test]
fn bad_invocations_exit_2_with_a_reason() {
    let r = collided("bad-args", &[("db dir/migrations/0002_mine.sql", "m;\n")]);
    for args in [vec!["-C"], vec!["--nope"], vec!["no-such-base-branch"]] {
        let out = r.run(&args);
        assert_eq!(out.status.code(), Some(2), "{args:?}");
    }
    let out = bash()
        .arg(Repo::script())
        .arg("-C")
        .arg(
            r.dir
                .join("no such folder")
                .to_string_lossy()
                .replace('\\', "/"),
        )
        .current_dir(std::env::temp_dir())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn a_temp_folder_with_spaces_and_non_ascii_works_and_is_cleaned_up() {
    let r = collided("tmpdir", &[("db dir/migrations/0002_mine.sql", "m;\n")]);
    r.git(&["rebase", "-q", "main"]);
    let tmp = r.dir.join("tmp dir é");
    std::fs::create_dir_all(&tmp).unwrap();
    let out = r.run_with(&[], &[("TMPDIR", &tmp.to_string_lossy())]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(r.files(M).contains(&"0003_mine.sql".to_string()));
    let left: Vec<String> = std::fs::read_dir(&tmp)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert!(left.is_empty(), "temp folders left behind: {left:?}");
}

#[test]
fn a_temp_folder_that_does_not_exist_is_a_clean_refusal() {
    let r = collided("no-tmp", &[("db dir/migrations/0002_mine.sql", "m;\n")]);
    r.git(&["rebase", "-q", "main"]);
    let gone = r.dir.join("no such temp");
    let out = r.run_with(&[], &[("TMPDIR", &gone.to_string_lossy())]);
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(
        r.files(M),
        ["0001_init.sql", "0002_main.sql", "0002_mine.sql"]
    );
}

#[test]
fn a_clash_that_cannot_be_renamed_into_is_refused_without_half_a_rename() {
    // The target name is already an untracked file in the worktree. The script would stop
    // after moving the old name aside, leaving the branch half renamed; it must not.
    let r = collided("half", &[("db dir/migrations/0002_mine.sql", "m;\n")]);
    r.git(&["rebase", "-q", "main"]);
    r.write("db dir/migrations/0003_mine.sql", "untracked, not ours;\n");
    let before = r.git(&["status", "--porcelain", "--untracked-files=all"]);
    let out = r.run(&[]);
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(
        r.git(&["status", "--porcelain", "--untracked-files=all"]),
        before,
        "the script left the worktree changed when it refused"
    );
    assert!(r.files(M).contains(&"0002_mine.sql".to_string()));
    assert!(!r.files(M).iter().any(|f| f.contains("renumber")));
}

#[test]
fn a_large_branch_is_renumbered_in_order() {
    let mut adds: Vec<(String, String)> = vec![];
    for n in 2..=201 {
        adds.push((
            format!("db dir/migrations/{n:04}_m{n}.sql"),
            format!("{n};\n"),
        ));
    }
    let refs: Vec<(&str, &str)> = adds.iter().map(|(p, t)| (p.as_str(), t.as_str())).collect();
    let r = collided("large", &refs);
    r.git(&["rebase", "-q", "main"]);
    let start = std::time::Instant::now();
    let out = r.ok(&[]);
    assert!(start.elapsed() < std::time::Duration::from_secs(120));
    assert_eq!(out.matches("renamed ").count(), 200, "{out}");
    let files = r.files(M);
    assert_eq!(files.len(), 202);
    assert_eq!(files[2], "0003_m2.sql");
    assert_eq!(files[201], "0202_m201.sql");
    assert_eq!(r.read("db dir/migrations/0202_m201.sql"), "201;\n");
}

// ---- large branches: over 20 files are renamed in one pass when no new name is an old one ----

#[test]
fn a_large_branch_whose_new_names_are_old_ones_is_renumbered() {
    let paths: Vec<String> = (2..=23)
        .map(|n| format!("db dir/migrations/{n:04}_x.sql"))
        .collect();
    let texts: Vec<String> = (2..=23).map(|n| format!("{n};\n")).collect();
    let adds: Vec<(&str, &str)> = paths
        .iter()
        .zip(&texts)
        .map(|(p, t)| (p.as_str(), t.as_str()))
        .collect();
    let r = collided("large-reused", &adds);
    r.git(&["rebase", "-q", "main"]);
    r.ok(&[]);
    assert_eq!(r.files(M).len(), 24);
    assert_eq!(r.read("db dir/migrations/0003_x.sql"), texts[0]);
    assert_eq!(r.read("db dir/migrations/0024_x.sql"), texts[21]);
}

#[test]
fn a_failure_partway_through_a_large_branch_undoes_the_renames() {
    let paths: Vec<String> = (2..=23)
        .map(|n| format!("db dir/migrations/{n:04}_m{n}.sql"))
        .collect();
    let adds: Vec<(&str, &str)> = paths.iter().map(|p| (p.as_str(), "m;\n")).collect();
    let r = collided("large-partway", &adds);
    r.git(&["rebase", "-q", "main"]);
    r.write(
        "fail.sh",
        "git() { case \"$1 ${3-}\" in mv*/0012_m12.sql) return 1 ;; esac; command git \"$@\"; }\n",
    );
    let env = r.root.join("fail.sh").to_string_lossy().replace('\\', "/");
    let out = r.run_with(&[], &[("BASH_ENV", &env)]);
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{err}");
    // Straight to the new name: the one-pass route, not the two-pass one.
    assert!(
        err.contains("0012_m12.sql to db dir/migrations/0013_m12.sql"),
        "{err}"
    );
    assert!(err.contains("undid its changes"), "{err}");
    assert_eq!(
        r.git(&["status", "--porcelain", "--untracked-files=no"]),
        ""
    );
}

#[test]
fn a_file_named_dash_does_not_stop_the_files_after_it() {
    // grep reads standard input for a path of `-`, which used to end the loop over the files.
    let r = collided(
        "dash",
        &[
            ("db dir/migrations/0002_mine.sql", "m;\n"),
            ("-", "0002_mine.sql\n"),
            ("z.txt", "see 0002_mine.sql\n"),
        ],
    );
    r.git(&["rebase", "-q", "main"]);
    r.ok(&[]);
    assert_eq!(r.read("-"), "0003_mine.sql\n");
    assert_eq!(r.read("z.txt"), "see 0003_mine.sql\n");
}

#[test]
fn references_are_updated_in_every_batch_of_a_long_list_of_files() {
    // The changed files are searched in batches of about 6000 characters of paths: these make
    // three, with a reference in each.
    let fillers: Vec<String> = (0..150)
        .map(|n| format!("notes/{n:03}_{}.txt", "x".repeat(80)))
        .collect();
    let mut adds: Vec<(&str, &str)> = fillers.iter().map(|p| (p.as_str(), "none\n")).collect();
    adds[75].1 = "0002_mine\n";
    adds.extend([
        ("db dir/migrations/0002_mine.sql", "m;\n"),
        ("a.txt", "0002_mine\n"),
        ("z.txt", "0002_mine\n"),
    ]);
    let r = collided("batches", &adds);
    r.git(&["rebase", "-q", "main"]);
    let out = r.ok(&[]);
    let updated: Vec<&str> = out
        .lines()
        .filter_map(|l| l.strip_prefix("updated "))
        .collect();
    assert_eq!(updated, ["a.txt", fillers[75].as_str(), "z.txt"]);
    for file in updated {
        assert_eq!(r.read(file), "0003_mine\n", "{file}");
    }
}

// ---- after review -------------------------------------------------------------------------

#[test]
fn a_bare_number_is_listed_with_or_without_its_zeros() {
    let r = collided(
        "unpadded",
        &[
            ("db dir/migrations/0002_mine.sql", "m;\n"),
            (
                "src/v.rs",
                "const V: u32 = 2;\n// see 0002\nconst W: u32 = 12;\n",
            ),
        ],
    );
    r.git(&["rebase", "-q", "main"]);
    let out = r.ok(&[]);
    assert!(
        out.contains("check: src/v.rs:1: const V: u32 = 2;"),
        "{out}"
    );
    assert!(out.contains("check: src/v.rs:2: // see 0002"), "{out}");
    assert!(!out.contains("src/v.rs:3"), "{out}");
}

#[test]
fn a_name_that_two_folders_renumber_differently_is_listed_not_rewritten() {
    let r = Repo::new("two-folders");
    r.commit(&[
        ("a/migrations/0001_x.sql", "1;\n"),
        ("b/migrations/0001_x.sql", "1;\n"),
    ]);
    r.git(&["checkout", "-qb", "branch"]);
    r.commit(&[
        ("a/migrations/0002_init.sql", "a;\n"),
        ("b/migrations/0002_init.sql", "b;\n"),
        ("list.txt", "0002_init.sql\nother\n"),
    ]);
    r.git(&["checkout", "-q", "main"]);
    // Only `a` takes the number.
    r.commit(&[("a/migrations/0002_main.sql", "main;\n")]);
    r.git(&["checkout", "-q", "branch"]);
    r.git(&["rebase", "-q", "main"]);
    let out = r.ok(&[]);
    assert_eq!(r.files("a/migrations")[2], "0003_init.sql");
    assert_eq!(r.files("b/migrations"), ["0001_x.sql", "0002_init.sql"]);
    assert_eq!(r.read("list.txt"), "0002_init.sql\nother\n");
    assert!(out.contains("check: list.txt:1: 0002_init.sql"), "{out}");
}

#[test]
fn a_name_two_folders_renumber_alike_is_rewritten() {
    let r = Repo::new("two-alike");
    r.commit(&[
        ("a/migrations/0001_x.sql", "1;\n"),
        ("b/migrations/0001_x.sql", "1;\n"),
    ]);
    r.git(&["checkout", "-qb", "branch"]);
    r.commit(&[
        ("a/migrations/0002_init.sql", "a;\n"),
        ("b/migrations/0002_init.sql", "b;\n"),
        ("list.txt", "0002_init,0002_init 0002_init\n0002_init\n"),
    ]);
    r.git(&["checkout", "-q", "main"]);
    r.commit(&[
        ("a/migrations/0002_main.sql", "main;\n"),
        ("b/migrations/0002_main.sql", "main;\n"),
    ]);
    r.git(&["checkout", "-q", "branch"]);
    r.git(&["rebase", "-q", "main"]);
    r.ok(&[]);
    assert_eq!(
        r.read("list.txt"),
        "0003_init,0003_init 0003_init\n0003_init\n"
    );
}

#[test]
fn a_failure_partway_undoes_the_renames_and_edits() {
    let r = collided(
        "partway",
        &[
            ("db dir/migrations/0002_mine.sql", "m;\n"),
            ("a.txt", "0002_mine\n"),
            ("z.txt", "0002_mine\n"),
        ],
    );
    r.git(&["rebase", "-q", "main"]);
    let z = r.root.join("z.txt");
    let set = |readonly: bool| {
        let mut p = std::fs::metadata(&z).unwrap().permissions();
        #[allow(clippy::permissions_set_readonly_false)]
        p.set_readonly(readonly);
        std::fs::set_permissions(&z, p).unwrap();
    };
    set(true);
    // Root writes to read-only files, so there is nothing to fail there.
    if std::fs::OpenOptions::new().append(true).open(&z).is_ok() {
        return;
    }
    let out = r.run(&[]);
    set(false);
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(
        r.git(&["status", "--porcelain", "--untracked-files=all"]),
        ""
    );
    assert_eq!(r.read("a.txt"), "0002_mine\n");
    assert!(r.files(M).contains(&"0002_mine.sql".to_string()));
    assert_eq!(String::from_utf8_lossy(&out.stdout), "");
}

/// Runs the script on a collided branch with `shell` loaded first, to make a command fail.
fn run_with_shell(tag: &str, shell: &str) -> (Repo, Output) {
    let r = collided(
        tag,
        &[
            ("db dir/migrations/0002_mine.sql", "m;\n"),
            ("a.txt", "0002_mine\n"),
        ],
    );
    r.git(&["rebase", "-q", "main"]);
    // Untracked, and inside the scratch repo so it goes with it.
    r.write("fail.sh", shell);
    let env = r.root.join("fail.sh").to_string_lossy().replace('\\', "/");
    let out = r.run_with(&[], &[("BASH_ENV", &env)]);
    (r, out)
}

#[test]
fn a_rewrite_that_fails_never_empties_a_file() {
    let (r, out) = run_with_shell(
        "sed-fails",
        "sed() { case \"$*\" in *-f*/first*) return 1 ;; esac; command sed \"$@\"; }\n",
    );
    let err = String::from_utf8_lossy(&out.stderr).to_string();
    assert_eq!(out.status.code(), Some(2), "{err}");
    assert!(err.contains("undid its changes"), "{err}");
    assert_eq!(r.read("a.txt"), "0002_mine\n");
    assert_eq!(
        r.git(&["status", "--porcelain", "--untracked-files=no"]),
        ""
    );
}

#[test]
fn an_undo_that_fails_says_so() {
    let (r, out) = run_with_shell(
        "undo-fails",
        "git() { case \"$1 ${3-}\" in mv*.renumber-1) return 1 ;; esac; command git \"$@\"; }\n",
    );
    let err = String::from_utf8_lossy(&out.stderr).to_string();
    assert_eq!(out.status.code(), Some(2), "{err}");
    assert!(!err.contains("undid its changes"), "{err}");
    assert!(err.contains("git reset --hard HEAD"), "{err}");
    // The advice works.
    r.git(&["reset", "-q", "--hard", "HEAD"]);
    assert!(r.files(M).contains(&"0002_mine.sql".to_string()));
    assert_eq!(
        r.git(&["status", "--porcelain", "--untracked-files=no"]),
        ""
    );
}
