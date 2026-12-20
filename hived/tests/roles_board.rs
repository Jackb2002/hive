//! Task roles (docs/roles.md): the board's `role:` field through the parser, the store, board
//! sync and the schema, in temporary folders and databases.

use hived::board;
use hived::db;
use hived::model::{Role, Stage};
use hived::store::SqliteStore;
use hived::tools::{HiveTools, ListTasksInput};
use rusqlite::{Connection, params};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

/// A fresh folder with a registered project `kiln` whose board is `.hive/board.md`.
struct Project {
    dir: PathBuf,
}

impl Project {
    fn new(board: &str) -> Self {
        static N: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "hived-roles-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join(".hive")).unwrap();
        let p = Project { dir };
        p.store()
            .register_project("kiln", &p.dir.to_string_lossy(), "")
            .unwrap();
        p.write(board);
        p
    }

    fn store(&self) -> SqliteStore {
        SqliteStore::open(&self.dir.join("hive.db"))
            .unwrap()
            .with_project("kiln")
    }

    fn board(&self) -> PathBuf {
        self.dir.join(".hive/board.md")
    }

    fn read(&self) -> String {
        std::fs::read_to_string(self.board()).unwrap()
    }

    fn write(&self, text: &str) {
        std::fs::write(self.board(), text).unwrap();
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// One task per role, then one with no role.
fn board_with_every_role() -> String {
    let mut b = String::from("# Board: kiln\n");
    for (i, r) in Role::ALL.iter().enumerate() {
        b += &format!(
            "\n## T{n}: {r} job\n- status: planned\n- depends: none\n- owner: none\n- role: {r}\n\
             - files: part{n}/**\n- spec: docs/{r}.md\n- done-when:\n  - [ ] done\n",
            n = i + 1
        );
    }
    b += "\n## T9: plain job\n- status: planned\n- depends: none\n- owner: none\n\
          - files: part9/**\n- spec: docs/plain.md\n- done-when:\n  - [ ] done\n";
    b
}

fn roles(s: &SqliteStore) -> Vec<(String, Option<Role>)> {
    s.list_tasks(ListTasksInput::default())
        .unwrap()
        .into_iter()
        .map(|v| (v.task.id, v.task.role))
        .collect()
}

fn expected_roles() -> Vec<(String, Option<Role>)> {
    let mut v: Vec<_> = Role::ALL
        .iter()
        .enumerate()
        .map(|(i, r)| (format!("T{}", i + 1), Some(*r)))
        .collect();
    v.push(("T9".into(), None));
    v
}

#[test]
fn every_role_round_trips_through_the_board() {
    let text = board_with_every_role();
    let b = board::parse(&text).unwrap();
    let got: Vec<_> = b.tasks.iter().map(|t| (t.id.clone(), t.role)).collect();
    assert_eq!(got, expected_roles());
    assert_eq!(board::render(&b), text, "the canonical form is unchanged");
    assert_eq!(board::parse(&board::render(&b)).unwrap(), b);
}

#[test]
fn an_unknown_role_fails_with_its_line() {
    let text = "# Board: kiln\n\n## T1: a\n- status: planned\n- role: developer\n\n\
                ## T2: b\n- status: planned\n- depends: T1\n- role: Designer\n";
    let e = board::parse(text).unwrap_err();
    assert_eq!(e.line, 10, "{e}");
    assert!(e.message.contains("unknown role `Designer`"), "{e}");
    assert!(e.to_string().starts_with("board.md line 10:"), "{e}");
}

#[test]
fn role_round_trips_through_the_store() {
    let p = Project::new("# Board: kiln\n");
    let s = p.store();
    let b = board::parse(&board_with_every_role()).unwrap();
    s.import_board("kiln", &b).unwrap();
    assert_eq!(roles(&s), expected_roles());
    // A fresh store over the same file reads them back too.
    assert_eq!(roles(&p.store()), expected_roles());
    assert_eq!(s.export_board("kiln").unwrap().tasks, b.tasks);

    s.write_board_file("kiln", &p.board()).unwrap();
    assert_eq!(p.read(), board_with_every_role());

    // Re-importing a board that changes or drops a role updates it.
    let mut changed = b.clone();
    changed.tasks[0].role = Some(Role::Writer);
    changed.tasks[1].role = None;
    s.import_board("kiln", &changed).unwrap();
    let got = roles(&s);
    assert_eq!(got[0].1, Some(Role::Writer));
    assert_eq!(got[1].1, None);
}

#[test]
fn role_reaches_task_view_json() {
    let p = Project::new("# Board: kiln\n");
    let s = p.store();
    s.import_board("kiln", &board::parse(&board_with_every_role()).unwrap())
        .unwrap();
    let views = s.list_tasks(ListTasksInput::default()).unwrap();
    let json = serde_json::to_value(&views).unwrap();
    assert_eq!(json[2]["role"], "designer");
    assert_eq!(json[8]["role"], serde_json::Value::Null);
}

#[test]
fn role_round_trips_through_sync() {
    let start = "# Board: kiln\n\n## T1: Design the menu\n- status: planned\n- depends: none\n\
                 - owner: none\n- role: designer\n- files: ui/**\n- spec: docs/ui.md\n\
                 - done-when:\n  - [ ] mock-up\n\n## T2: Docs\n- status: planned\n\
                 - depends: none\n- owner: none\n- files: docs/**\n- spec: docs/x.md\n\
                 - done-when:\n  - [ ] written\n";
    let p = Project::new(start);
    let s = p.store();
    let r = s.sync_board("kiln", &p.board()).unwrap();
    assert!(r.imported);
    assert!(!r.written, "a canonical board with roles is left alone");
    assert_eq!(p.read(), start);
    assert_eq!(
        roles(&s),
        [("T1".into(), Some(Role::Designer)), ("T2".into(), None)]
    );

    // Adding a role to a known task in the file is a definition change.
    let edited = start.replace(
        "- owner: none\n- files: docs/**",
        "- owner: none\n- role: writer\n- files: docs/**",
    );
    p.write(&edited);
    let r = s.sync_board("kiln", &p.board()).unwrap();
    assert_eq!(r.updated, ["T2"]);
    assert_eq!(roles(&s)[1].1, Some(Role::Writer));

    // So is taking one away.
    p.write(&edited.replace("- role: designer\n", ""));
    let r = s.sync_board("kiln", &p.board()).unwrap();
    assert_eq!(r.updated, ["T1"]);
    assert_eq!(
        roles(&s),
        [("T1".into(), None), ("T2".into(), Some(Role::Writer))]
    );
    // Stages are hived's; a role edit doesn't touch them.
    let views = s.list_tasks(ListTasksInput::default()).unwrap();
    assert!(views.iter().all(|v| v.task.stage == Stage::Planned));

    // A board with a bad role is refused and changes nothing.
    p.write(&edited.replace("- role: writer", "- role: poet"));
    let r = s.sync_board("kiln", &p.board()).unwrap();
    assert_eq!(
        r.error.as_deref(),
        Some("board.md line 17: unknown role `poet`")
    );
    assert_eq!(roles(&s)[1].1, Some(Role::Writer));
}

const TS: &str = "2026-12-21T10:42:07Z";

fn add_task(c: &Connection, id: &str, role: Option<&str>) -> rusqlite::Result<usize> {
    c.execute(
        "INSERT INTO tasks (project, id, title, stage, stage_since, updated_at, role)
         VALUES ('kiln', ?1, 't', 'planned', ?2, ?2, ?3)",
        params![id, TS, role],
    )
}

#[test]
fn role_check_matches_enum() {
    let c = db::open_in_memory().unwrap();
    c.execute(
        "INSERT INTO projects (name, root, updated_at) VALUES ('kiln', '/k', ?1)",
        [TS],
    )
    .unwrap();
    for (i, r) in Role::ALL.iter().enumerate() {
        add_task(&c, &format!("T{i}"), Some(r.as_str())).unwrap();
    }
    add_task(&c, "T50", None).unwrap();
    assert!(add_task(&c, "T99", Some("implementer")).is_err());
}

#[test]
fn upgrading_keeps_tasks_with_no_role() {
    // A database as v1.1 left it: every migration before the one that adds `tasks.role`.
    let before = db::MIGRATIONS.len() - 1;
    let mut c = Connection::open_in_memory().unwrap();
    for sql in &db::MIGRATIONS[..before] {
        c.execute_batch(sql).unwrap();
    }
    c.pragma_update(None, "user_version", before as i64)
        .unwrap();
    c.execute(
        "INSERT INTO projects (name, root, updated_at) VALUES ('kiln', '/k', ?1)",
        [TS],
    )
    .unwrap();
    c.execute(
        "INSERT INTO tasks (project, id, title, stage, stage_since, updated_at)
         VALUES ('kiln', 'T1', 'old', 'planned', ?1, ?1)",
        [TS],
    )
    .unwrap();
    db::migrate(&mut c).unwrap();
    let role: Option<String> = c
        .query_row("SELECT role FROM tasks WHERE id = 'T1'", [], |r| r.get(0))
        .unwrap();
    assert_eq!(role, None);
    add_task(&c, "T2", Some("analyst")).unwrap();
}
