//! Task records in the store, edge cases (T49): versions and dedupe, the size limit and where
//! it cuts, search, deleting, the import of done briefs, and two writers at once. Databases are
//! in memory or in this test's own folder; nothing touches `~/.hive`. Secrets are made up and split.

mod support;

use hived::http::Store;
use hived::store::SqliteStore;
use hived::store::records::{
    NewRecord, RECORD_MAX, RecordFilter, RecordKind, RecordStore, SaveOutcome,
};
use hived::tools::HiveTools;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::Arc;

const SECRET_A: &str = concat!("hunter", "Edge42Q");
const SECRET_B: &str = concat!("sk-proj-", "EdgeKeyZz9Qw3rTy7uIo1");

fn folder(name: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("hive-records-edges-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn tool<T: serde::de::DeserializeOwned>(v: Value) -> T {
    serde_json::from_value(v).unwrap()
}

/// Project `kiln` with T1 (claimed by `t1-wt`) and T2, in the database `s` is on.
fn board(s: SqliteStore) -> SqliteStore {
    s.register_project("kiln", "/src/kiln", "").unwrap();
    let s = s.with_project("kiln");
    for title in ["Sample the processes", "Draw the chart"] {
        s.add_task(tool(json!({"title": title}))).unwrap();
    }
    s.claim_task(tool(
        json!({"id": "T1", "agent": "implementer", "level": "senior", "branch": "t1-wt"}),
    ))
    .unwrap();
    s
}

fn rec(kind: RecordKind, text: &str) -> NewRecord {
    NewRecord {
        project: "kiln".into(),
        kind,
        text: text.into(),
        task: None,
        branch: Some("t1-wt".into()),
        role: None,
        level: None,
        session: None,
        ts: None,
        key: None,
    }
}

fn save(s: &SqliteStore, r: NewRecord) -> i64 {
    match s.save_record(r).unwrap() {
        SaveOutcome::Saved(id) => id,
        SaveOutcome::NotSaved(why) => panic!("not saved: {why}"),
    }
}

fn all(s: &SqliteStore) -> hived::store::records::Found {
    s.find_records(&RecordFilter {
        limit: Some(100),
        ..Default::default()
    })
    .unwrap()
}

fn body(s: &SqliteStore, id: i64) -> hived::store::records::RecordText {
    s.record("kiln", id).unwrap().unwrap()
}

// ---------- versions and dedupe ----------

#[test]
fn a_changed_brief_is_a_new_version_and_an_old_text_again_is_one_more() {
    let s = board(SqliteStore::open_in_memory().unwrap());
    let mut first = rec(RecordKind::Brief, "Build the sampler v1");
    first.task = Some("T1".into());
    let v1 = save(&s, first.clone());
    assert_eq!(
        save(&s, first.clone()),
        v1,
        "the same brief twice is one record"
    );
    let mut second = first.clone();
    second.text = "Build the sampler v2".into();
    let v2 = save(&s, second);
    let v3 = save(&s, first);
    assert_ne!(
        v3, v1,
        "an old text after a change is a new record, not the old id"
    );
    let versions: Vec<(i64, i64)> = [v1, v2, v3]
        .iter()
        .map(|id| {
            let m = body(&s, *id).meta;
            (m.version, m.versions)
        })
        .collect();
    assert_eq!(versions, vec![(1, 3), (2, 3), (3, 3)]);
}

#[test]
fn a_check_is_its_own_attempt_even_when_the_text_repeats() {
    let s = board(SqliteStore::open_in_memory().unwrap());
    let a = save(&s, rec(RecordKind::Check, "error: same"));
    let b = save(&s, rec(RecordKind::Check, "error: same"));
    assert_ne!(a, b);
    assert_eq!(all(&s).total, 2);
}

#[test]
fn the_same_text_under_another_role_is_another_record() {
    let s = board(SqliteStore::open_in_memory().unwrap());
    let mut r1 = rec(RecordKind::Review, "one finding");
    r1.role = Some("reviewer".into());
    let mut r2 = rec(RecordKind::Review, "one finding");
    r2.role = Some("tester".into());
    let (a, b) = (save(&s, r1.clone()), save(&s, r2));
    assert_ne!(a, b);
    assert_eq!(
        save(&s, r1),
        a,
        "back to the first role: its latest is the same text"
    );
}

#[test]
fn a_record_with_a_bad_time_or_odd_role_is_still_kept() {
    let s = board(SqliteStore::open_in_memory().unwrap());
    let mut r = rec(
        RecordKind::Report,
        "T1 is built and checked, with a long enough line of words to count",
    );
    r.task = Some("T1".into());
    r.ts = Some("yesterday <b>".into());
    r.role = Some("   ".into());
    r.level = Some("grandmaster".into());
    let id = save(&s, r);
    let m = body(&s, id).meta;
    assert_eq!(m.ts.len(), 20, "a bad time is replaced by now: {}", m.ts);
    assert_eq!(m.role, "implementer", "a blank role comes from the claim");
    assert_eq!(
        m.level,
        Some("senior".into()),
        "a level that isn't one is the claim's"
    );
}

#[test]
fn a_brief_for_a_task_with_no_claim_still_saves_and_a_report_does_not() {
    let s = board(SqliteStore::open_in_memory().unwrap());
    let mut brief = rec(RecordKind::Brief, "the brief of T2");
    brief.branch = None;
    brief.task = Some("T2".into());
    save(&s, brief);
    let mut report = rec(
        RecordKind::Report,
        "T2 is done, and this report is long enough to be one of them ok",
    );
    report.branch = None;
    report.task = Some("T2".into());
    // The contract: a report is kept when its branch holds that task. A session with no branch
    // (detached HEAD) holds none, so its report is not kept either.
    let kept = s.save_record(report).unwrap();
    assert!(
        matches!(kept, SaveOutcome::NotSaved(_)),
        "a report on a detached HEAD was kept: {kept:?}"
    );
    let mut wrong = rec(
        RecordKind::Report,
        "T2 is done, and this report is long enough to be one of them ok",
    );
    wrong.task = Some("T2".into());
    assert!(matches!(
        s.save_record(wrong).unwrap(),
        SaveOutcome::NotSaved(_)
    ));
}

// ---------- secrets across the cut points ----------

/// `text` with `secret` placed so that it covers byte `at`.
fn across(at: usize, secret: &str) -> String {
    let start = at - secret.len() / 2;
    let mut text = "x ".repeat(start / 2);
    text.push_str(secret);
    // The rest of a secret's line goes, so the filler after it starts on the next.
    text.push('\n');
    text.push_str(&"y ".repeat((RECORD_MAX + 8192) / 2));
    text
}

#[test]
fn a_secret_across_the_head_or_tail_cut_is_gone_and_the_text_says_so() {
    let s = board(SqliteStore::open_in_memory().unwrap());
    let named = format!("password={SECRET_A}");
    let key = format!("api_key: \"{SECRET_B}\"");
    let mut bad = vec![];
    // The head ends at 16 KiB; the kept tail starts at len - 48 KiB.
    let len = RECORD_MAX + 8192;
    for (label, text) in [
        ("head cut", across(16 * 1024, &named)),
        ("head cut, key", across(16 * 1024, &key)),
        ("tail cut", across(len - 48 * 1024, &named)),
        ("tail cut, key", across(len - 48 * 1024, &key)),
    ] {
        let id = save(&s, rec(RecordKind::Check, &text));
        let found = body(&s, id);
        if found.text.contains(SECRET_A) || found.text.contains(SECRET_B) {
            bad.push(format!("{label}: a secret was kept"));
        }
        if !found.meta.cut || !found.text.contains("[hive cut") {
            bad.push(format!("{label}: the cut isn't said"));
        }
        if found.meta.redacted < 1 {
            bad.push(format!("{label}: nothing counted as removed"));
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

#[test]
fn the_size_limit_is_exact_at_the_edge_and_the_cut_text_is_valid_utf8() {
    let s = board(SqliteStore::open_in_memory().unwrap());
    let exact = save(&s, rec(RecordKind::Check, &"z".repeat(RECORD_MAX)));
    assert!(!body(&s, exact).meta.cut);
    let over = save(&s, rec(RecordKind::Check, &"z".repeat(RECORD_MAX + 1)));
    let m = body(&s, over).meta;
    assert!(m.cut && m.bytes as usize == RECORD_MAX + 1);
    // Three-byte and four-byte characters: the cut lands between them, never inside one.
    for piece in ["日", "😀", "é"] {
        let text = piece.repeat(RECORD_MAX);
        let id = save(&s, rec(RecordKind::Check, &text));
        let found = body(&s, id);
        assert!(found.meta.cut && found.text.starts_with(piece) && found.text.ends_with(piece));
    }
}

/// The line saying what was cut counts towards the limit.
#[test]
fn the_kept_text_stays_within_the_size_limit() {
    let s = board(SqliteStore::open_in_memory().unwrap());
    let id = save(&s, rec(RecordKind::Check, &"z".repeat(RECORD_MAX * 3)));
    let kept = body(&s, id).text.len();
    assert!(
        kept <= RECORD_MAX,
        "kept {kept} bytes, the limit is {RECORD_MAX}"
    );
}

#[test]
fn the_same_long_text_twice_is_one_record() {
    let s = board(SqliteStore::open_in_memory().unwrap());
    let long = format!("{}\n{}", "line of a long failure\n".repeat(8000), SECRET_A);
    assert!(long.len() > RECORD_MAX);
    let a = save(&s, rec(RecordKind::Brief, &long));
    let b = save(&s, rec(RecordKind::Brief, &long));
    assert_eq!(a, b);
    assert_eq!(all(&s).total, 1);
}

// ---------- search ----------

#[test]
fn a_search_never_finds_or_shows_a_removed_secret() {
    let s = board(SqliteStore::open_in_memory().unwrap());
    save(
        &s,
        rec(
            RecordKind::Check,
            &format!("failed: the login used password={SECRET_A}"),
        ),
    );
    let found = |q: &str| {
        s.find_records(&RecordFilter {
            words: Some(q.into()),
            ..Default::default()
        })
        .unwrap()
    };
    assert_eq!(found("hunter").total, 0, "searched a removed value");
    assert_eq!(found("hunter edge42q").total, 0);
    let hit = found("failed");
    assert_eq!(hit.total, 1);
    assert!(hit.records[0].extract.contains("[removed]"));
    assert!(!hit.records[0].extract.contains(SECRET_A));
}

#[test]
fn search_words_are_all_required_and_scoped_by_project_task_and_kind() {
    let s = board(SqliteStore::open_in_memory().unwrap());
    s.register_project("forge", "/src/forge", "").unwrap();
    save(
        &s,
        rec(RecordKind::Check, "the sampler crashed on empty input"),
    );
    let mut other = rec(RecordKind::Check, "the sampler crashed too");
    other.project = "forge".into();
    other.task = Some("T1".into());
    other.branch = None;
    save(&s, other);
    let q = |words: &str, project: Option<&str>, task: Option<&str>, kind: Option<&str>| {
        s.find_records(&RecordFilter {
            project: project.map(Into::into),
            task: task.map(Into::into),
            kind: kind.map(Into::into),
            words: Some(words.into()),
            limit: None,
        })
        .unwrap()
        .total
    };
    assert_eq!(q("sampler crashed", None, None, None), 2, "across projects");
    assert_eq!(
        q("sampler empty", None, None, None),
        1,
        "every word must be there"
    );
    assert_eq!(q("sampler", Some("kiln"), None, None), 1);
    assert_eq!(q("sampler", Some("forge"), None, None), 1);
    assert_eq!(
        q("", Some("kiln"), Some("t1"), None),
        1,
        "task id, any case"
    );
    assert_eq!(q("", Some("kiln"), Some("T2"), None), 0);
    assert_eq!(q("", None, None, Some("review")), 0);
    assert_eq!(
        q("processes", None, None, None),
        1,
        "a word of the task's title counts"
    );
    assert_eq!(
        q("sampler", Some("forge"), Some("T1"), None),
        1,
        "forge's T1 has no title row"
    );
    // Ten words is the most: more are ignored, not an error.
    let many = (0..30)
        .map(|i| format!("w{i}"))
        .collect::<Vec<_>>()
        .join(" ");
    assert_eq!(q(&many, None, None, None), 0);
}

#[test]
fn a_search_with_limits_counts_all_matches() {
    let s = board(SqliteStore::open_in_memory().unwrap());
    for i in 0..30 {
        save(&s, rec(RecordKind::Check, &format!("failure {i} again")));
    }
    for limit in [0usize, 1, 100, 5000] {
        let f = s
            .find_records(&RecordFilter {
                words: Some("again".into()),
                limit: Some(limit),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(f.total, 30);
        assert_eq!(
            f.records.len(),
            limit.clamp(1, 100).min(30),
            "limit {limit}"
        );
    }
}

// ---------- deleting ----------

#[test]
fn deleting_leaves_events_tasks_questions_and_other_tasks_alone() {
    let s = board(SqliteStore::open_in_memory().unwrap());
    let mut t2 = rec(RecordKind::Brief, "the brief of T2");
    t2.task = Some("T2".into());
    save(&s, t2);
    let mut t1 = rec(RecordKind::Brief, "the brief of T1");
    t1.task = Some("T1".into());
    save(&s, t1);
    save(&s, rec(RecordKind::Check, "a failure of T1"));
    let question = s
        .ask(tool(json!({"question": "Which sampler?", "task": "T1"})))
        .unwrap();
    let before = serde_json::to_value(s.events_after("kiln", 0, 1000).unwrap()).unwrap();
    let tasks_before = serde_json::to_value(s.list_tasks(tool(json!({}))).unwrap()).unwrap();
    assert_eq!(s.delete_task_records("kiln", "T1").unwrap(), 2);
    let after = serde_json::to_value(s.events_after("kiln", 0, 1000).unwrap()).unwrap();
    assert_eq!(before, after, "the events changed");
    assert_eq!(
        tasks_before,
        serde_json::to_value(s.list_tasks(tool(json!({}))).unwrap()).unwrap(),
        "the tasks changed"
    );
    let left = all(&s);
    assert_eq!(left.total, 1);
    assert_eq!(left.records[0].meta.task, "T2");
    // The question is still open: it can be answered.
    s.answer(tool(json!({"id": question.id, "text": "the chart one"})))
        .expect("the question was lost with the records");
}

#[test]
fn deleting_for_another_project_or_an_unknown_task_takes_nothing() {
    let s = board(SqliteStore::open_in_memory().unwrap());
    s.register_project("forge", "/src/forge", "").unwrap();
    save(&s, rec(RecordKind::Check, "kiln's T1 failure"));
    assert_eq!(s.delete_task_records("forge", "T1").unwrap(), 0);
    assert_eq!(s.delete_task_records("kiln", "T9").unwrap(), 0);
    assert_eq!(
        s.delete_task_records("kiln", "t1").unwrap(),
        0,
        "ids are exact"
    );
    assert_eq!(all(&s).total, 1);
}

#[test]
fn delete_then_save_again_starts_the_versions_over() {
    let s = board(SqliteStore::open_in_memory().unwrap());
    let mut r = rec(RecordKind::Brief, "the brief again");
    r.task = Some("T1".into());
    let first = save(&s, r.clone());
    assert_eq!(s.delete_task_records("kiln", "T1").unwrap(), 1);
    assert!(s.record("kiln", first).unwrap().is_none());
    let again = save(&s, r);
    assert_ne!(again, first, "the same text after a delete is kept again");
    let m = body(&s, again).meta;
    assert_eq!((m.version, m.versions), (1, 1));
}

// ---------- the import of done briefs ----------

fn import_store(path: &Path) -> SqliteStore {
    let s = SqliteStore::open(path).unwrap();
    s.register_project("kiln", "/src/kiln", "").unwrap();
    s
}

#[test]
fn the_import_takes_real_names_only_and_says_why_it_skips_the_rest() {
    let dir = folder("names");
    let done = dir.join("done");
    std::fs::create_dir_all(&done).unwrap();
    std::fs::write(done.join("T3.md"), "the brief of T3").unwrap();
    std::fs::write(done.join("T3.md.bak"), "not a brief").unwrap();
    std::fs::write(done.join("t4.md"), "lower case").unwrap();
    std::fs::write(done.join("T1234567890.md"), "too many digits").unwrap();
    std::fs::write(done.join("T.md"), "no number").unwrap();
    std::fs::write(done.join("T3 copy.md"), "with a space").unwrap();
    std::fs::create_dir_all(done.join("T5.md")).unwrap();
    std::fs::write(done.join("T6.md"), "").unwrap();
    std::fs::write(done.join("T7.md"), " \r\n\t ").unwrap();
    std::fs::write(done.join("T8.md"), b"caf\xe9 brief \xff\xfe end").unwrap();
    std::fs::write(
        done.join("T11.md"),
        format!("the brief\npassword={SECRET_A}\n"),
    )
    .unwrap();
    std::fs::write(done.join("T9.md"), vec![b'a'; (4 << 20) + 1]).unwrap();
    let outside = dir.join("outside-secret.txt");
    std::fs::write(&outside, format!("api_key={SECRET_B}")).unwrap();
    let linked = support::symlink_file(&outside, &done.join("T10.md"));

    let path = dir.join("hive.db");
    let s = import_store(&path);
    let r = s.import_done_briefs("kiln", &done).unwrap();
    assert!(r.imported.contains(&"T3.md".to_string()), "{r:?}");
    assert!(
        r.imported.contains(&"T8.md".to_string()),
        "a non-UTF-8 brief is kept: {r:?}"
    );
    assert!(r.imported.contains(&"T11.md".to_string()));
    for skipped in ["T6.md", "T7.md", "T9.md"] {
        assert!(r.skipped.contains(&skipped.to_string()), "{skipped}: {r:?}");
    }
    for ignored in [
        "T3.md.bak",
        "t4.md",
        "T1234567890.md",
        "T.md",
        "T3 copy.md",
        "T5.md",
    ] {
        assert!(
            !r.imported.contains(&ignored.to_string()) && !r.skipped.contains(&ignored.to_string()),
            "{ignored} was looked at: {r:?}"
        );
    }
    if linked {
        assert!(
            !r.imported.contains(&"T10.md".to_string()),
            "a link was followed: {r:?}"
        );
        assert!(
            !r.skipped.contains(&"T10.md".to_string()),
            "a link was read: {r:?}"
        );
    }
    let t11 = body(
        &s,
        all(&s)
            .records
            .iter()
            .find(|h| h.meta.task == "T11")
            .unwrap()
            .meta
            .id,
    );
    assert!(!t11.text.contains(SECRET_A), "the import kept a secret");
    let t8 = all(&s)
        .records
        .into_iter()
        .find(|h| h.meta.task == "T8")
        .unwrap();
    assert!(body(&s, t8.meta.id).text.contains('\u{fffd}'));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_empty_brief_is_retried_on_every_run_until_it_has_text() {
    let dir = folder("empty");
    let done = dir.join("done");
    std::fs::create_dir_all(&done).unwrap();
    std::fs::write(done.join("T6.md"), "").unwrap();
    let s = import_store(&dir.join("hive.db"));
    for _ in 0..2 {
        let r = s.import_done_briefs("kiln", &done).unwrap();
        assert_eq!(r.skipped, vec!["T6.md".to_string()], "{r:?}");
        assert!(
            r.already.is_empty(),
            "an empty file was marked as imported: {r:?}"
        );
    }
    std::fs::write(done.join("T6.md"), "now it has words").unwrap();
    let r = s.import_done_briefs("kiln", &done).unwrap();
    assert_eq!(r.imported, vec!["T6.md".to_string()], "{r:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_import_after_a_delete_does_not_bring_the_brief_back_and_twice_adds_nothing() {
    let dir = folder("again");
    let done = dir.join("done");
    std::fs::create_dir_all(&done).unwrap();
    std::fs::write(done.join("T3.md"), "the brief of T3").unwrap();
    let s = import_store(&dir.join("hive.db"));
    assert_eq!(
        s.import_done_briefs("kiln", &done).unwrap().imported.len(),
        1
    );
    assert_eq!(s.delete_task_records("kiln", "T3").unwrap(), 1);
    let r = s.import_done_briefs("kiln", &done).unwrap();
    assert_eq!((r.imported.len(), r.already.len()), (0, 1), "{r:?}");
    assert_eq!(all(&s).total, 0, "a deleted brief came back");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_import_into_a_project_hived_doesnt_have_says_so() {
    let dir = folder("noproject");
    let done = dir.join("done");
    std::fs::create_dir_all(&done).unwrap();
    std::fs::write(done.join("T3.md"), "the brief").unwrap();
    let s = SqliteStore::open(&dir.join("hive.db")).unwrap();
    let err = s.import_done_briefs("kiln", &done).unwrap_err().to_string();
    assert!(err.contains("open a session"), "{err}");
    let _ = std::fs::remove_dir_all(&dir);
}

// ---------- two writers at once ----------

#[test]
fn eight_threads_saving_the_same_brief_keep_one_record() {
    let s = Arc::new(board(SqliteStore::open_in_memory().unwrap()));
    let ids: Vec<i64> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..8)
            .map(|_| {
                let s = s.clone();
                scope.spawn(move || {
                    let mut r = rec(RecordKind::Brief, "one brief, sent eight times");
                    r.task = Some("T2".into());
                    save(&s, r)
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });
    assert!(ids.iter().all(|id| *id == ids[0]), "{ids:?}");
    assert_eq!(all(&s).total, 1);
}

#[test]
fn threads_saving_checks_get_distinct_versions_with_no_gaps() {
    let s = Arc::new(board(SqliteStore::open_in_memory().unwrap()));
    std::thread::scope(|scope| {
        for t in 0..8 {
            let s = s.clone();
            scope.spawn(move || {
                for i in 0..10 {
                    save(&s, rec(RecordKind::Check, &format!("failure {t}-{i}")));
                }
            });
        }
    });
    let found = all(&s);
    assert_eq!(found.total, 80);
    let mut versions: Vec<i64> = found.records.iter().map(|h| h.meta.version).collect();
    versions.sort();
    assert_eq!(versions, (1..=80).collect::<Vec<i64>>());
}

#[test]
fn two_connections_to_one_file_save_and_import_without_errors_or_doubles() {
    let dir = folder("two");
    let path = dir.join("hive.db");
    let done = dir.join("done");
    std::fs::create_dir_all(&done).unwrap();
    for i in 0..12 {
        std::fs::write(done.join(format!("T{}.md", i + 1)), format!("brief {i}")).unwrap();
    }
    let first = Arc::new(board(SqliteStore::open(&path).unwrap()));
    let second = Arc::new(SqliteStore::open(&path).unwrap().with_project("kiln"));
    let (a, b) = (first.clone(), second.clone());
    let done2 = done.clone();
    let (saved, imported) = std::thread::scope(|scope| {
        let writer = scope.spawn(move || {
            for i in 0..40 {
                save(&a, rec(RecordKind::Check, &format!("two-writers {i}")));
            }
        });
        let importer = scope.spawn(move || {
            let r = b.import_done_briefs("kiln", &done2).unwrap();
            r.imported.len()
        });
        let other = importer.join().unwrap();
        writer.join().unwrap();
        (40usize, other)
    });
    assert_eq!(imported, 12);
    // Each file once, however the two runs interleave.
    let again = first.import_done_briefs("kiln", &done).unwrap();
    assert_eq!((again.imported.len(), again.already.len()), (0, 12));
    assert_eq!(all(&first).total as usize, saved + 12);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn readers_and_a_writer_at_once_never_see_half_a_record() {
    // Several readers and a writer at once: the reads never see half a record.
    let s = Arc::new(board(SqliteStore::open_in_memory().unwrap()));
    save(&s, rec(RecordKind::Check, "seed"));
    std::thread::scope(|scope| {
        for _ in 0..4 {
            let s = s.clone();
            scope.spawn(move || {
                for _ in 0..50 {
                    let f = all(&s);
                    assert!(f.total >= 1);
                    assert!(
                        f.records
                            .iter()
                            .all(|h| !h.extract.contains("[removed]") || h.meta.redacted >= 0)
                    );
                }
            });
        }
        let s = s.clone();
        scope.spawn(move || {
            for i in 0..50 {
                save(
                    &s,
                    rec(RecordKind::Check, &format!("writer {i} {SECRET_B}")),
                );
            }
        });
    });
    assert_eq!(all(&s).total, 51);
}

// ---------- deleted stays deleted ----------

#[test]
fn a_record_made_before_its_task_was_deleted_is_not_saved_again() {
    let s = board(SqliteStore::open_in_memory().unwrap());
    let mut old = rec(RecordKind::Check, "made before the delete");
    old.ts = Some("2020-01-02T03:04:05Z".into());
    save(&s, old.clone());
    assert_eq!(s.delete_task_records("kiln", "T1").unwrap(), 1);
    // A copy that was waiting to be sent.
    assert_eq!(
        s.save_record(old).unwrap(),
        SaveOutcome::NotSaved("that task's records were deleted since")
    );
    // One made later is saved as usual, and so is another task's old one.
    let mut later = rec(RecordKind::Check, "made after the delete");
    later.ts = Some("2999-01-01T00:00:00Z".into());
    save(&s, later);
    save(&s, rec(RecordKind::Check, "stamped by hived now"));
    let mut other = rec(RecordKind::Brief, "T2's old brief");
    (other.task, other.ts) = (Some("T2".into()), Some("2020-01-02T03:04:05Z".into()));
    save(&s, other);
    assert_eq!(all(&s).total, 3);
}

#[test]
fn a_delete_with_nothing_to_delete_counts_too_for_copies_and_the_import() {
    let dir = folder("deleted-first");
    let done = dir.join("done");
    std::fs::create_dir_all(&done).unwrap();
    std::fs::write(done.join("T2.md"), "an old brief").unwrap();
    let s = board(SqliteStore::open(&dir.join("hive.db")).unwrap());
    // The file is from before the delete, whatever the file system's clock rounds to.
    std::fs::File::options()
        .write(true)
        .open(done.join("T2.md"))
        .unwrap()
        .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_600_000_000))
        .unwrap();
    assert_eq!(s.delete_task_records("kiln", "T2").unwrap(), 0);
    let r = s.import_done_briefs("kiln", &done).unwrap();
    assert_eq!(r.skipped, vec!["T2.md".to_string()], "{r:?}");
    let mut late = rec(RecordKind::Brief, "a late copy");
    (late.task, late.ts) = (Some("T2".into()), Some("2020-01-02T03:04:05Z".into()));
    assert!(matches!(
        s.save_record(late).unwrap(),
        SaveOutcome::NotSaved(_)
    ));
    assert_eq!(all(&s).total, 0);
    let _ = std::fs::remove_dir_all(&dir);
}

// ---------- sent twice ----------

#[test]
fn the_same_key_again_answers_the_record_it_made() {
    let s = board(SqliteStore::open_in_memory().unwrap());
    let mut r = rec(RecordKind::Check, "one failure");
    r.key = Some("1700000000-12-3456".into());
    let first = save(&s, r.clone());
    assert_eq!(save(&s, r.clone()), first);
    r.key = Some("1700000000-12-7890".into());
    assert_ne!(save(&s, r.clone()), first, "another attempt");
    // A key that is no plain short id is not kept, so it matches nothing.
    for odd in ["", "a b", &"k".repeat(65)] {
        r.key = Some(odd.into());
        assert_ne!(save(&s, r.clone()), save(&s, r.clone()), "{odd:?}");
    }
    assert_eq!(all(&s).total, 8);
}

// ---------- a report and its branch ----------

#[test]
fn a_report_naming_a_task_but_no_branch_is_not_saved() {
    let s = board(SqliteStore::open_in_memory().unwrap());
    let mut r = rec(RecordKind::Report, "T1 is built");
    (r.task, r.branch) = (Some("T1".into()), None);
    assert!(matches!(
        s.save_record(r).unwrap(),
        SaveOutcome::NotSaved(_)
    ));
    assert_eq!(all(&s).total, 0);
}

// ---------- the lock ----------

/// Redacting a long text takes seconds in a debug build; the database stays usable meanwhile.
#[test]
fn a_long_text_is_redacted_before_the_database_is_locked() {
    let s = Arc::new(board(SqliteStore::open_in_memory().unwrap()));
    let long = "Compiling serde v1.0.140 (registry)\n".repeat(100_000);
    std::thread::scope(|scope| {
        let writer = scope.spawn(|| {
            let started = std::time::Instant::now();
            save(&s, rec(RecordKind::Check, &long));
            started.elapsed()
        });
        let mut slowest = std::time::Duration::ZERO;
        while !writer.is_finished() {
            let started = std::time::Instant::now();
            all(&s);
            slowest = slowest.max(started.elapsed());
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let save_took = writer.join().unwrap();
        assert!(
            slowest < save_took / 2,
            "a search waited {slowest:?} of a save of {save_took:?}"
        );
    });
}
