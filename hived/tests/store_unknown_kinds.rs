//! A database written by a newer hived can hold event kinds this build doesn't know. Reads skip
//! them instead of failing, so an older copy still running in some session keeps working.

use hived::board;
use hived::http::Store;
use hived::store::SqliteStore;

const BOARD: &str = "# Board: kiln\n\n## T1: Core\n- status: planned\n- files: core/**\n";

#[test]
fn reads_skip_event_kinds_this_build_does_not_know() {
    let dir = std::env::temp_dir().join(format!("hived-unknown-kinds-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("hive.db");

    let s = SqliteStore::open(&path).unwrap().with_project("kiln");
    s.register_project("kiln", "/src/kiln", "").unwrap();
    s.import_board("kiln", &board::parse(BOARD).unwrap())
        .unwrap();
    let before = s.events_after("kiln", 0, 100).unwrap().len();

    // What a newer hived would have stored, bypassing this build's CHECK on kinds.
    let raw = rusqlite::Connection::open(&path).unwrap();
    raw.pragma_update(None, "ignore_check_constraints", true)
        .unwrap();
    for ts in ["2026-12-20T16:40:00Z", "2026-12-20T16:40:01Z"] {
        raw.execute(
            "INSERT INTO events (ts, project, kind, task, data) VALUES (?1, 'kiln', 'task.future', 'T1', '{}')",
            [ts],
        )
        .unwrap();
    }
    raw.execute(
        "INSERT INTO events (ts, project, kind, data) VALUES ('2026-12-20T16:40:02Z', 'kiln', 'session.start', '{}')",
        [],
    )
    .unwrap();
    drop(raw);

    let after = s.events_after("kiln", 0, 100).unwrap();
    assert_eq!(after.len(), before + 1, "only the known event is new");
    assert!(after.iter().all(|e| e.kind.as_str() != "task.future"));
    // A stream cursor past the unknown ones still reaches the known one.
    let last_known = after.last().unwrap().id.unwrap();
    assert!(s.events_after("kiln", last_known, 100).unwrap().is_empty());
    let state = s.project("kiln").unwrap().expect("kiln is registered");
    assert_eq!(state.events.last().unwrap().id, Some(last_known));

    let _ = std::fs::remove_dir_all(&dir);
}
