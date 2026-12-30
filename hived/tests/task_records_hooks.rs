//! Runs `scripts/test-task-records.sh` (T49): the gate and `event.sh` against a real hived of
//! the test's own, up, down and older.

mod support;

use std::path::{Path, PathBuf};
use std::process::Command;

/// `bash`, on Windows the Git Bash next to `git`: `Command::new("bash")` can find another.
fn bash() -> Command {
    if cfg!(windows)
        && let Some(path) = std::env::var_os("PATH")
    {
        let found: Option<PathBuf> = std::env::split_paths(&path)
            .filter(|d| d.join("git.exe").is_file())
            .filter_map(|d| d.parent().map(|p| p.join("bin").join("bash.exe")))
            .find(|b| b.is_file());
        if let Some(bash) = found {
            return Command::new(bash);
        }
    }
    Command::new("bash")
}

#[test]
fn the_hooks_and_event_sh_keep_records() {
    support::die_with_the_tests();
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../scripts/test-task-records.sh");
    let out = bash()
        .arg(script.to_string_lossy().replace('\\', "/"))
        .env("HIVED", env!("CARGO_BIN_EXE_hived").replace('\\', "/"))
        .env("HIVE_TEST_PORT", support::spare_port().to_string())
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{said}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    eprintln!("{said}");
}
