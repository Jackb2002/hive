//! Hook edge cases for task records (T49), run by `scripts/test-task-records-edges.sh`: hived
//! down, answering 404, 500, nothing, or never answering; a full or damaged unsent folder; two
//! flushes at once; and the stop gate's exit code, stdout and stderr against `main`'s gate.sh.
//! This file starts the dummy servers, the script starts its own hived, and nothing touches
//! `~/.hive` or port 7473.

mod support;

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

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

#[derive(Clone, Copy, PartialEq, Debug)]
enum Mode {
    /// Answers 202 to every request, and keeps each request's path and body in the folder.
    Records,
    /// Answers 404 to everything: an older hived.
    NotFound,
    /// Answers 500 to everything.
    Failing,
    /// Takes the connection and never answers.
    Hang,
    /// Takes the connection and closes it at once: no answer at all.
    Silent,
}

/// Starts a server in `mode` on a spare port and returns the port. Requests are numbered from 1.
fn server(mode: Mode, dir: &Path) -> u16 {
    let port = support::spare_port();
    let listener = TcpListener::bind(("127.0.0.1", port)).expect("bind");
    let dir = dir.to_path_buf();
    let count = Arc::new(AtomicUsize::new(0));
    let held = Arc::new(Mutex::new(Vec::<TcpStream>::new()));
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut s) = stream else { continue };
            match mode {
                Mode::Silent => drop(s),
                Mode::Hang => held.lock().unwrap().push(s),
                _ => {
                    let (path, body) = read_request(&mut s);
                    let n = count.fetch_add(1, Ordering::SeqCst) + 1;
                    eprintln!("[dummy {mode:?} #{n}] {path} {} bytes", body.len());
                    let answer = match mode {
                        Mode::Records => {
                            let _ = std::fs::write(
                                dir.join(format!("{n:04}.req")),
                                format!("{path}\n{body}"),
                            );
                            "HTTP/1.1 202 Accepted\r\nContent-Length: 8\r\nConnection: close\r\n\r\n{\"id\":1}"
                        }
                        Mode::NotFound => {
                            "HTTP/1.1 404 Not Found\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}"
                        }
                        _ => {
                            "HTTP/1.1 500 Internal Server Error\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}"
                        }
                    };
                    let _ = s.write_all(answer.as_bytes());
                }
            }
        }
    });
    port
}

/// The request line's path and the body (Content-Length bytes, or what is there).
fn read_request(s: &mut TcpStream) -> (String, String) {
    let mut raw = Vec::new();
    let mut buf = [0u8; 8192];
    let head_end = loop {
        if let Some(at) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
            break at + 4;
        }
        match s.read(&mut buf) {
            Ok(0) | Err(_) => return (String::new(), String::new()),
            Ok(n) => raw.extend_from_slice(&buf[..n]),
        }
    };
    let head = String::from_utf8_lossy(&raw[..head_end]).into_owned();
    let path = head
        .split_whitespace()
        .nth(1)
        .unwrap_or_default()
        .to_string();
    let length: usize = head
        .lines()
        .find_map(|l| {
            let (k, v) = l.split_once(':')?;
            k.eq_ignore_ascii_case("content-length")
                .then(|| v.trim().parse().ok())
                .flatten()
        })
        .unwrap_or(0);
    while raw.len() < head_end + length {
        match s.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => raw.extend_from_slice(&buf[..n]),
        }
    }
    let end = raw.len().min(head_end + length);
    (
        path,
        String::from_utf8_lossy(&raw[head_end..end]).into_owned(),
    )
}

/// Runs the script's `part` with the dummy servers' ports, and says what it printed on failure.
fn run_part(part: &str, dir: &Path) {
    let scripts = Path::new(env!("CARGO_MANIFEST_DIR")).join("../scripts");
    let script = scripts.join("test-task-records-edges.sh");
    let rec_dir = dir.join("recorded");
    std::fs::create_dir_all(&rec_dir).unwrap();
    let main_gate = Command::new("git")
        .current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join(".."))
        .args(["show", "main:scripts/gate.sh"])
        .output()
        .unwrap();
    assert!(
        main_gate.status.success(),
        "git show main:scripts/gate.sh failed"
    );
    let main_gate_path = dir.join("main-gate.sh");
    std::fs::write(&main_gate_path, &main_gate.stdout).unwrap();
    let down = support::spare_port();
    let out = bash()
        .arg(script.to_string_lossy().replace('\\', "/"))
        .env("HIVED", env!("CARGO_BIN_EXE_hived").replace('\\', "/"))
        .env("HIVE_TEST_PART", part)
        .env("HIVE_TEST_PORT", support::spare_port().to_string())
        .env("HIVE_TEST_DOWN", down.to_string())
        .env("HIVE_TEST_REC", server(Mode::Records, &rec_dir).to_string())
        .env(
            "HIVE_TEST_REC_DIR",
            rec_dir.to_string_lossy().replace('\\', "/"),
        )
        .env("HIVE_TEST_404", server(Mode::NotFound, dir).to_string())
        .env("HIVE_TEST_500", server(Mode::Failing, dir).to_string())
        .env("HIVE_TEST_HANG", server(Mode::Hang, dir).to_string())
        .env("HIVE_TEST_SILENT", server(Mode::Silent, dir).to_string())
        .env(
            "HIVE_TEST_MAIN_GATE",
            main_gate_path.to_string_lossy().replace('\\', "/"),
        )
        .env("HIVE_TEST_WORK", dir.to_string_lossy().replace('\\', "/"))
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stdout);
    eprintln!("{said}");
    assert!(
        out.status.success(),
        "{part}:\n{said}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(said.contains("PASS:"), "the script ran no checks:\n{said}");
    assert!(!said.contains("FAIL:"), "{said}");
}

/// A folder for one test's files, emptied first.
fn folder(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "hive-records-hooks-edges-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn hooks_keep_records_when_hived_is_down_odd_or_full() {
    support::die_with_the_tests();
    let dir = folder("hooks");
    run_part("hooks", &dir);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_stop_gate_matches_main_for_every_stop() {
    support::die_with_the_tests();
    let dir = folder("gate");
    run_part("gate", &dir);
    let _ = std::fs::remove_dir_all(&dir);
}
