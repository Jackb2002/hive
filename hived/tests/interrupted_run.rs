//! An interrupted test run leaves no hived behind: a child run of this test binary starts a
//! plain `hived`, which never exits by itself, and is then killed. Its hived must go with it.
//! Windows only: there a child outlives a killed parent (see `support::die_with_the_tests`).

#![cfg(windows)]

mod support;

use std::io::{BufRead, BufReader};
use std::net::TcpStream;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const DIR: &str = "HIVED_INTERRUPTED_DIR";

fn serving(port: u16) -> bool {
    TcpStream::connect(("127.0.0.1", port)).is_ok()
}

fn wait_until(limit: Duration, mut done: impl FnMut() -> bool) -> bool {
    let start = Instant::now();
    while !done() {
        if start.elapsed() > limit {
            return false;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    true
}

/// The child run: starts hived on the given port and database, says its pid, and waits to be
/// killed. Does nothing in an ordinary run.
#[test]
fn child_that_gets_killed() {
    let Ok(dir) = std::env::var(DIR) else {
        return;
    };
    let dir = std::path::PathBuf::from(dir);
    let mut hived = support::hived()
        .env("HIVE_DB", dir.join("hive.db"))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    println!("HIVED {}", hived.id());
    std::thread::sleep(Duration::from_secs(60));
    // Only reached if nothing killed this run.
    let _ = hived.kill();
    let _ = hived.wait();
}

#[test]
fn a_killed_test_process_takes_its_hived_with_it() {
    let dir = std::env::temp_dir().join(format!("hived-interrupted-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let port = support::spare_port();
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "child_that_gets_killed",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(DIR, &dir)
        .env("HIVE_PORT", port.to_string())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let pid: u32 = BufReader::new(child.stdout.take().unwrap())
        .lines()
        .map_while(Result::ok)
        .find_map(|l| l.split("HIVED ").nth(1).map(|p| p.trim().parse().unwrap()))
        .expect("the child run said no pid");
    let started = wait_until(Duration::from_secs(20), || serving(port));

    child.kill().unwrap();
    child.wait().unwrap();
    let gone = wait_until(Duration::from_secs(10), || !serving(port));
    if !gone {
        support::kill(pid);
    }
    let _ = std::fs::remove_dir_all(&dir);
    assert!(started, "hived never served port {port}");
    assert!(gone, "hived {pid} outlived the killed test process");
}

/// `support::spare_port`: no port twice, and each one's neighbour stays taken, which is what
/// keeps other test processes off it.
#[test]
fn a_spare_port_is_handed_out_once_and_stays_reserved() {
    let ports: Vec<u16> = (0..8)
        .map(|_| std::thread::spawn(|| (0..25).map(|_| support::spare_port()).collect::<Vec<_>>()))
        .collect::<Vec<_>>()
        .into_iter()
        .flat_map(|t| t.join().unwrap())
        .collect();
    let mut once = ports.clone();
    once.sort_unstable();
    once.dedup();
    assert_eq!(once.len(), 200, "a port was handed out twice: {ports:?}");
    for port in ports {
        assert!(
            std::net::TcpListener::bind(("127.0.0.1", port + 1)).is_err(),
            "{port} isn't reserved"
        );
    }
}
