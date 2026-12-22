//! Windows spellings of the live database and of scratch folders, seen through a running
//! `hived --mcp`: a scratch project must never reach the live database however its path or
//! HIVE_DB is written, and a folder that only looks like a temp folder must not count as one.
//! Every run sets HOME to a folder of its own (so `~/.hive` is never the real one) and its own
//! HIVE_PORT. The helpers that name Windows forms are Windows-only; the missing-folder case runs
//! everywhere.

mod support;

use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const SCRATCH: &str =
    "this is a scratch project, so hive is off; set HIVE_DB to use a test database";

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> TempDir {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("hived-spell-{tag}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        TempDir(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        for _ in 0..50 {
            if std::fs::remove_dir_all(&self.0).is_ok() {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

fn spare_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn project_at(dir: &Path, name: &str) {
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(
        dir.join("hive.toml"),
        format!("[project]\nname = \"{name}\"\n"),
    )
    .unwrap();
}

/// Runs `hived --mcp` with `cwd` as its working directory, HOME = `home`, and HIVE_DB as given
/// (unset when `None`). Calls `list_tasks`. Returns (is_error, text).
fn list_tasks(cwd: &Path, home: &Path, hive_db: Option<&Path>) -> (bool, String) {
    support::die_with_the_tests();
    let tag = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let err = home.join(format!("stderr-{tag}.log"));
    let mut cmd = support::hived();
    support::clear_env(&mut cmd);
    cmd.arg("--mcp")
        .current_dir(cwd)
        .env("HOME", home)
        .env("HIVE_PORT", spare_port().to_string())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(std::fs::File::create(&err).unwrap());
    if let Some(db) = hive_db {
        cmd.env("HIVE_DB", db);
    }
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => panic!("can't start hived in {}: {e}", cwd.display()),
    };
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut send = |msg: Value| {
        writeln!(stdin, "{msg}").unwrap();
        stdin.flush().unwrap();
    };
    let mut reply = |id: u64| -> Value {
        loop {
            let mut line = String::new();
            assert!(stdout.read_line(&mut line).unwrap() > 0, "no answer {id}");
            let m: Value = serde_json::from_str(&line).unwrap();
            if m["id"] == json!(id) {
                return m;
            }
        }
    };
    send(
        json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
        "protocolVersion": "2025-06-18", "capabilities": {},
        "clientInfo": {"name": "t", "version": "0"}}}),
    );
    reply(1);
    send(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
    send(json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call",
        "params": {"name": "list_tasks", "arguments": {}}}));
    let answer = reply(2);
    let result = &answer["result"];
    let text = result["content"][0]["text"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let is_error = result["isError"] == json!(true);
    // Let it end on its own: closing stdin is a clean end of the session.
    drop(stdin);
    let start = Instant::now();
    while child.try_wait().unwrap().is_none() {
        if start.elapsed() > Duration::from_secs(20) {
            support::kill(child.id());
            panic!("hived still running 20 s after stdin closed");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    (is_error, text)
}

fn assert_scratch(answer: (bool, String)) {
    assert!(answer.0, "expected the scratch error, got: {}", answer.1);
    assert_eq!(answer.1, SCRATCH);
}

/// The live database is `<home>/.hive/hive.db`. Its folder must not be created by a scratch run.
fn live_db(home: &Path) -> PathBuf {
    home.join(".hive").join("hive.db")
}

#[cfg(windows)]
fn make_live_db(home: &Path) -> PathBuf {
    let db = live_db(home);
    std::fs::create_dir_all(db.parent().unwrap()).unwrap();
    // An empty file: hived opens it only if it wrongly decides to use the live database.
    std::fs::write(&db, b"").unwrap();
    db
}

/// The 8.3 short form of an existing path, or None when the volume has none.
#[cfg(windows)]
fn short_form(path: &Path) -> Option<PathBuf> {
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetShortPathNameW(long: *const u16, short: *mut u16, len: u32) -> u32;
    }
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut buf = vec![0u16; 1024];
    // SAFETY: both buffers are valid for the lengths given.
    let n = unsafe { GetShortPathNameW(wide.as_ptr(), buf.as_mut_ptr(), buf.len() as u32) };
    if n == 0 || n as usize >= buf.len() {
        return None;
    }
    Some(PathBuf::from(std::ffi::OsString::from_wide(
        &buf[..n as usize],
    )))
}

/// Windows form with `/` between the parts.
#[cfg(windows)]
fn slashed(path: &Path) -> String {
    path.to_str().unwrap().replace('\\', "/")
}

// ---- Live database, spelled several ways (Windows) ----

#[cfg(windows)]
#[test]
fn live_db_with_forward_slashes_is_skipped() {
    let tmp = TempDir::new("fwd");
    let home = tmp.0.join("home");
    let db = make_live_db(&home);
    let project = tmp.0.join("p");
    project_at(&project, "fwd");
    assert_scratch(list_tasks(&project, &home, Some(Path::new(&slashed(&db)))));
    assert_eq!(
        std::fs::metadata(&db).unwrap().len(),
        0,
        "the live db was written"
    );
}

#[cfg(windows)]
#[test]
fn live_db_with_verbatim_prefix_is_skipped() {
    let tmp = TempDir::new("verbatim");
    let home = tmp.0.join("home");
    let db = make_live_db(&home);
    let project = tmp.0.join("p");
    project_at(&project, "verbatim");
    let spelled = PathBuf::from(format!(r"\\?\{}", db.display()));
    assert_scratch(list_tasks(&project, &home, Some(&spelled)));
}

#[cfg(windows)]
#[test]
fn live_db_with_a_lowercase_drive_letter_is_skipped() {
    let tmp = TempDir::new("drive");
    let home = tmp.0.join("home");
    let db = make_live_db(&home);
    let project = tmp.0.join("p");
    project_at(&project, "drive");
    let s = db.display().to_string();
    let mut chars = s.chars();
    let first = chars.next().unwrap().to_ascii_lowercase();
    let lower = format!("{first}{}", chars.as_str());
    assert_scratch(list_tasks(&project, &home, Some(Path::new(&lower))));
}

#[cfg(windows)]
#[test]
fn live_db_through_its_8dot3_short_name_is_skipped() {
    let tmp = TempDir::new("short");
    let home = tmp.0.join("homelab-long-name");
    let db = make_live_db(&home);
    let Some(short_dir) = short_form(&home.join(".hive")) else {
        eprintln!("SKIP: this volume has no 8.3 short names");
        return;
    };
    assert_ne!(
        short_dir,
        home.join(".hive"),
        "the short name is the long one"
    );
    let project = tmp.0.join("p");
    project_at(&project, "short");
    let spelled = short_dir.join("hive.db");
    assert_scratch(list_tasks(&project, &home, Some(&spelled)));
    assert_eq!(std::fs::metadata(&db).unwrap().len(), 0);
}

#[cfg(windows)]
#[test]
fn live_db_through_a_subst_drive_is_skipped() {
    let tmp = TempDir::new("subst");
    let home = tmp.0.join("home");
    let db = make_live_db(&home);
    // A drive letter nothing uses; `subst` needs no rights.
    let Some(letter) = ('G'..='Z')
        .rev()
        .find(|c| !Path::new(&format!("{c}:\\")).exists())
    else {
        eprintln!("SKIP: no free drive letter");
        return;
    };
    let drive = format!("{letter}:");
    let made = Command::new("subst")
        .arg(&drive)
        .arg(&home)
        .output()
        .expect("run subst");
    if !made.status.success() {
        eprintln!(
            "SKIP: subst failed: {}",
            String::from_utf8_lossy(&made.stderr)
        );
        return;
    }
    let project = tmp.0.join("p");
    project_at(&project, "subst");
    let spelled = PathBuf::from(format!(r"{drive}\.hive\hive.db"));
    let answer = list_tasks(&project, &home, Some(&spelled));
    let _ = Command::new("subst").args([drive.as_str(), "/D"]).output();
    assert_scratch(answer);
    assert_eq!(std::fs::metadata(&db).unwrap().len(), 0);
}

#[cfg(windows)]
#[test]
fn live_db_with_a_trailing_dot_is_skipped() {
    // Windows drops a trailing dot, so `hive.db.` is the live file.
    let tmp = TempDir::new("dot");
    let home = tmp.0.join("home");
    let db = make_live_db(&home);
    let project = tmp.0.join("p");
    project_at(&project, "dot");
    let spelled = PathBuf::from(format!("{}.", db.display()));
    assert_scratch(list_tasks(&project, &home, Some(&spelled)));
}

#[cfg(windows)]
#[test]
fn live_db_as_an_alternate_stream_is_skipped() {
    // `hive.db::$DATA` opens the same file as `hive.db`. Expected to be skipped; see the report.
    let tmp = TempDir::new("stream");
    let home = tmp.0.join("home");
    let db = make_live_db(&home);
    let project = tmp.0.join("p");
    project_at(&project, "stream");
    let spelled = PathBuf::from(format!("{}::$DATA", db.display()));
    assert_scratch(list_tasks(&project, &home, Some(&spelled)));
}

/// Works on every system: a folder that doesn't exist yet, reached with `..` (the live folder
/// is `home\.hive`, and `home\missing\..\.hive\hive.db` is that same file).
#[test]
fn live_db_through_a_missing_folder_and_dotdot_is_skipped() {
    let tmp = TempDir::new("dotdot");
    let home = tmp.0.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let project = tmp.0.join("p");
    project_at(&project, "dotdot");
    let spelled = home
        .join("missing")
        .join("..")
        .join(".hive")
        .join("hive.db");
    assert_scratch(list_tasks(&project, &home, Some(&spelled)));
    assert!(!live_db(&home).exists(), "the live folder was created");
}

// ---- Scratch folders spelled several ways (Windows) ----

#[cfg(windows)]
#[test]
fn scratch_cwd_with_forward_slashes_says_scratch() {
    let tmp = TempDir::new("cwd-fwd");
    let home = tmp.0.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let project = tmp.0.join("p");
    project_at(&project, "cwd-fwd");
    let live = live_db(&home);
    assert_scratch(list_tasks(Path::new(&slashed(&project)), &home, None));
    assert!(!live.exists(), "the live db was created");
}

#[cfg(windows)]
#[test]
fn scratch_cwd_with_a_lowercase_drive_says_scratch() {
    let tmp = TempDir::new("cwd-lower");
    let home = tmp.0.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let project = tmp.0.join("p");
    project_at(&project, "cwd-lower");
    let s = project.display().to_string();
    let mut chars = s.chars();
    let first = chars.next().unwrap().to_ascii_lowercase();
    let lower = format!("{first}{}", chars.as_str());
    assert_scratch(list_tasks(Path::new(&lower), &home, None));
    assert!(!live_db(&home).exists());
}

#[cfg(windows)]
#[test]
fn scratch_cwd_in_its_8dot3_form_says_scratch() {
    let tmp = TempDir::new("cwd-short");
    let home = tmp.0.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let project = tmp.0.join("homelab-long-project");
    project_at(&project, "cwd-short");
    let Some(short) = short_form(&project) else {
        eprintln!("SKIP: this volume has no 8.3 short names");
        return;
    };
    assert_scratch(list_tasks(&short, &home, None));
    assert!(!live_db(&home).exists());
}

#[cfg(windows)]
#[test]
fn scratch_cwd_with_a_verbatim_prefix_says_scratch() {
    let tmp = TempDir::new("cwd-verbatim");
    let home = tmp.0.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let project = tmp.0.join("p");
    project_at(&project, "cwd-verbatim");
    let spelled = PathBuf::from(format!(r"\\?\{}", project.display()));
    assert_scratch(list_tasks(&spelled, &home, None));
    assert!(!live_db(&home).exists());
}

/// A folder named `Temp2` next to the temp folder is not scratch: hived answers normally, and
/// with HOME set to the test home it uses that home's database (never the real one).
#[cfg(windows)]
#[test]
fn temp2_next_to_the_temp_folder_is_not_scratch() {
    let tmp = TempDir::new("temp2");
    let home = tmp.0.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let temp = std::env::temp_dir();
    let Some(parent) = temp.parent() else {
        eprintln!("SKIP: temp folder has no parent");
        return;
    };
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let near = parent.join(format!("Temp2-hived-spell-{}-{nanos}", std::process::id()));
    struct Cleanup(PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let _clean = Cleanup(near.clone());
    project_at(&near.join("p"), "temp2");
    let (is_error, text) = list_tasks(&near.join("p"), &home, None);
    assert!(
        !text.contains("scratch"),
        "a Temp2 folder was taken for scratch: {text}"
    );
    assert!(!is_error, "{text}");
    assert!(
        live_db(&home).exists(),
        "the test home's database wasn't used"
    );
}

/// A folder under `scratchpad` is scratch wherever it sits, also with forward slashes.
#[cfg(windows)]
#[test]
fn scratchpad_folder_with_forward_slashes_says_scratch() {
    let tmp = TempDir::new("pad");
    let home = tmp.0.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let project = tmp.0.join("scratchpad").join("p");
    project_at(&project, "pad");
    assert_scratch(list_tasks(Path::new(&slashed(&project)), &home, None));
}
