//! Shared by the test files that start a hived, or that need what differs between systems.
//! Every test file starts hived through [`hived`], so an interrupted run leaves none behind.

// Each test file is its own crate and uses only some of this.
#![allow(dead_code)]

use std::path::Path;
use std::process::Command;

/// The `hived` this run built, as a command whose process ends with the test process.
pub fn hived() -> Command {
    die_with_the_tests();
    Command::new(env!("CARGO_BIN_EXE_hived"))
}

/// On Windows a child outlives a killed parent, and a leftover hived keeps
/// `target\debug\hived.exe` locked, so the next build fails with `Access is denied`. This puts
/// the test process in a job object that kills everything in it when the last handle closes,
/// which Windows does when the process ends, however it ends. Children join the job by
/// themselves. Elsewhere it does nothing: Ctrl-C signals the whole process group.
#[cfg(windows)]
pub fn die_with_the_tests() {
    use std::ffi::c_void;
    use std::sync::Once;

    #[repr(C)]
    #[derive(Default)]
    struct BasicLimits {
        process_user_time: i64,
        job_user_time: i64,
        flags: u32,
        min_working_set: usize,
        max_working_set: usize,
        active_processes: u32,
        affinity: usize,
        priority_class: u32,
        scheduling_class: u32,
    }

    #[repr(C)]
    #[derive(Default)]
    struct ExtendedLimits {
        basic: BasicLimits,
        io: [u64; 6],
        process_memory: usize,
        job_memory: usize,
        peak_process_memory: usize,
        peak_job_memory: usize,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateJobObjectW(attributes: *const c_void, name: *const u16) -> *mut c_void;
        fn SetInformationJobObject(
            job: *mut c_void,
            class: i32,
            info: *const c_void,
            len: u32,
        ) -> i32;
        fn AssignProcessToJobObject(job: *mut c_void, process: *mut c_void) -> i32;
        fn GetCurrentProcess() -> *mut c_void;
    }

    const EXTENDED_LIMIT_INFORMATION: i32 = 9;
    const KILL_ON_JOB_CLOSE: u32 = 0x2000;

    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let mut limits = ExtendedLimits::default();
        limits.basic.flags = KILL_ON_JOB_CLOSE;
        // SAFETY: plain Win32 calls; `limits` is the struct the class asks for and outlives the
        // call. The job handle is never closed: it closes when this process ends.
        unsafe {
            let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            assert!(!job.is_null(), "CreateJobObjectW failed");
            let set = SetInformationJobObject(
                job,
                EXTENDED_LIMIT_INFORMATION,
                (&raw const limits).cast(),
                size_of::<ExtendedLimits>() as u32,
            );
            assert!(set != 0, "SetInformationJobObject failed");
            let joined = AssignProcessToJobObject(job, GetCurrentProcess());
            assert!(joined != 0, "AssignProcessToJobObject failed");
        }
    });
}

#[cfg(not(windows))]
pub fn die_with_the_tests() {}

/// Kills the process with this id (one this test started).
pub fn kill(pid: u32) {
    let mut cmd = if cfg!(windows) {
        let mut c = Command::new("taskkill");
        c.args(["/F", "/PID"]);
        c
    } else {
        Command::new("kill")
    };
    let _ = cmd.arg(pid.to_string()).output();
}

/// Clears `cmd`'s environment but for what a process needs to run at all: PATH and the temp
/// folder, and on Windows SystemRoot (no sockets without it).
pub fn clear_env(cmd: &mut Command) {
    cmd.env_clear();
    for key in ["PATH", "TMPDIR", "TEMP", "TMP", "SystemRoot"] {
        if let Some(v) = std::env::var_os(key) {
            cmd.env(key, v);
        }
    }
}

/// A link at `link` to the folder `target`: a symlink, or on Windows a junction, which needs no
/// special rights. Remove it with [`unlink_dir`].
pub fn link_dir(target: &Path, link: &Path) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, link).unwrap();
    #[cfg(windows)]
    {
        let out = Command::new("cmd")
            .args(["/d", "/c", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "mklink /J {}: {}",
            link.display(),
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

/// Removes a link made by [`link_dir`], never what it points to.
pub fn unlink_dir(link: &Path) {
    let _ = if cfg!(windows) {
        std::fs::remove_dir(link)
    } else {
        std::fs::remove_file(link)
    };
}

/// A symlink at `link` to the file `target`, which need not exist. False, with the reason
/// printed, when this system won't make one (Windows without Developer Mode).
pub fn symlink_file(target: &Path, link: &Path) -> bool {
    #[cfg(unix)]
    let made = std::os::unix::fs::symlink(target, link);
    #[cfg(windows)]
    let made = std::os::windows::fs::symlink_file(target, link);
    match made {
        Ok(()) => true,
        Err(e) => {
            eprintln!("SKIP: can't make a file symlink on this system: {e}");
            false
        }
    }
}

/// A port for a hived this test starts, that no other test gets, in this process or any other.
/// Binding port 0 and letting go isn't enough: with several test files running at once, another
/// test's hived can take the port before ours does. So each port comes with its neighbour, held
/// until this process ends: whoever holds `port + 1` has `port`. The range is below the ones
/// Windows, macOS and Linux hand out by themselves.
pub fn spare_port() -> u16 {
    use std::net::TcpListener;
    use std::sync::Mutex;
    static HELD: Mutex<Vec<TcpListener>> = Mutex::new(Vec::new());
    const FIRST: u32 = 20_000;
    const PAIRS: u32 = 6_000;
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .subsec_nanos();
    let start = (nanos / 100).wrapping_add(std::process::id());
    for i in 0..PAIRS {
        let port = (FIRST + (start % PAIRS + i) % PAIRS * 2) as u16;
        let Ok(held) = TcpListener::bind(("127.0.0.1", port + 1)) else {
            continue; // another test's, or the system's
        };
        if TcpListener::bind(("127.0.0.1", port)).is_ok() {
            HELD.lock().unwrap_or_else(|e| e.into_inner()).push(held);
            return port;
        }
    }
    panic!("no spare port between {FIRST} and {}", FIRST + PAIRS * 2);
}
