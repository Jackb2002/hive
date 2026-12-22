//! T25 edge cases for `hive.toml`'s `[organiser] overlap` and `project.serial_files` values as
//! hived reads them, and for the file patterns they are compared with. Projects are temp git
//! repos with in-memory databases; nothing touches `~/.hive`, port 7473 or the main checkout.

use hived::model::Level;
use hived::store::SqliteStore;
use hived::tools::{AddTaskInput, ClaimTaskInput, HiveTools, Overlap, TaskView, ToolError};
use std::path::PathBuf;
use std::sync::Arc;

const REBASE: &str = "[organiser]\noverlap = \"rebase\"\n";

struct Project {
    dir: PathBuf,
    store: Arc<SqliteStore>,
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn temp(tag: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "hived-edges-toml-{tag}-{}-{nanos}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A temp repo whose `hive.toml` is `toml` (written as bytes, so odd encodings can be tested).
fn project_bytes(tag: &str, toml: &[u8]) -> Project {
    let dir = temp(tag);
    let root = dir.join("repo");
    std::fs::create_dir_all(&root).unwrap();
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(&root)
        .args(["init", "-q"])
        .output()
        .unwrap();
    assert!(out.status.success());
    std::fs::write(root.join("hive.toml"), toml).unwrap();
    let store = SqliteStore::open_in_memory()
        .unwrap()
        .with_project("kiln")
        .with_session("s-test");
    store
        .register_project("kiln", &root.to_string_lossy(), "")
        .unwrap();
    Project {
        dir,
        store: Arc::new(store),
    }
}

fn project(tag: &str, toml: &str) -> Project {
    project_bytes(tag, toml.as_bytes())
}

impl Project {
    /// A planned task with these files, added to the board.
    fn add(&self, files: &[&str]) -> String {
        self.store
            .add_task(AddTaskInput {
                title: "task".into(),
                files: files.iter().map(|f| f.to_string()).collect(),
                ..Default::default()
            })
            .unwrap()
            .task
            .id
    }

    fn claim(&self, id: &str) -> Result<TaskView, ToolError> {
        self.store.claim_task(ClaimTaskInput {
            id: id.into(),
            agent: "implementer".into(),
            level: Level::Senior,
            branch: format!("wt/{id}"),
        })
    }

    fn overlaps(&self) -> hived::tools::Overlaps {
        HiveTools::overlaps(&*self.store).unwrap()
    }
}

/// Whether a task with `files` (claimed first) and one with `others` meet under this project's
/// settings: the second one is listed as overlapping the first.
fn meets(toml: &str, running: &[&str], planned: &[&str]) -> bool {
    let p = project("meets", toml);
    let r = p.add(running);
    let q = p.add(planned);
    p.claim(&r).unwrap();
    p.overlaps().contains_key(&q)
}

/// The claim of the second task, after the first has been claimed.
fn second_claim(toml: &str, first: &[&str], second: &[&str]) -> Result<TaskView, ToolError> {
    let p = project("second", toml);
    let a = p.add(first);
    let b = p.add(second);
    p.claim(&a).unwrap();
    p.claim(&b)
}

fn serial_refused(e: &ToolError) -> bool {
    matches!(e, ToolError::SerialFiles { .. })
}

/// Whether a claim was refused because of serial files.
trait SerialRefusal {
    fn is_serial_refusal(&self) -> bool;
}

impl SerialRefusal for Result<TaskView, ToolError> {
    fn is_serial_refusal(&self) -> bool {
        matches!(self, Err(e) if serial_refused(e))
    }
}

// ---- the overlap key as written ---------------------------------------------------------

#[test]
fn spellings_of_the_overlap_key_that_hived_reads_as_rebase() {
    for toml in [
        "[organiser]\r\noverlap = \"rebase\"\r\n",
        "[organiser]\noverlap = 'rebase'\n",
        "[organiser]\noverlap = \"rebase\"   # tasks rebase at merge\n",
        "[ organiser ]\noverlap = \"rebase\"\n",
        "[organiser]   \n    overlap   =   \"rebase\"\n",
        "[project]\nname = \"kiln\"\n\n# [organiser]\n[organiser]\noverlap = \"rebase\"\n",
    ] {
        assert!(meets(toml, &["core/**"], &["core/x.rs"]), "{toml:?}");
    }
}

#[test]
fn spellings_that_are_not_the_setting_stay_refused() {
    for toml in [
        // Outside the section: a top-level key.
        "overlap = \"rebase\"\n[organiser]\nmax_children = 2\n",
        // In another section.
        "[workflow]\noverlap = \"rebase\"\n",
        // Commented out.
        "[organiser]\n# overlap = \"rebase\"\n",
        // Trailing space inside the quotes is a different value.
        "[organiser]\noverlap = \"rebase \"\n",
    ] {
        let e = second_claim(toml, &["core/**"], &["core/x.rs"]);
        assert!(
            matches!(e, Err(ToolError::FilesOverlap { .. })),
            "{toml:?}: {e:?}"
        );
    }
}

#[test]
fn a_byte_order_mark_before_the_organiser_section_is_still_read() {
    // PowerShell 5's `Set-Content -Encoding UTF8` writes a BOM, and this PC is Windows.
    let toml = format!("\u{feff}{REBASE}");
    assert!(
        meets(&toml, &["core/**"], &["core/x.rs"]),
        "BOM before [organiser] read as refuse"
    );
}

#[test]
fn a_byte_order_mark_before_the_project_section_keeps_serial_files() {
    let toml = "\u{feff}[project]\nname = \"kiln\"\nserial_files = \"Cargo.lock\"\n\
                [organiser]\noverlap = \"rebase\"\n";
    let p = project("bom-project", toml);
    let a = p.add(&["Cargo.lock"]);
    let b = p.add(&["Cargo.lock"]);
    p.claim(&a).unwrap();
    let e = p.claim(&b);
    assert!(
        e.is_serial_refusal(),
        "BOM before [project] lost serial_files: {e:?}"
    );
}

#[test]
fn valid_toml_spellings_hived_does_not_read_mean_refuse() {
    // Each is valid TOML for the same setting, but values go through a simple line parser
    // (docs/config.md): the default applies.
    let forms = [
        (
            "quoted table name",
            "[\"organiser\"]\noverlap = \"rebase\"\n",
        ),
        ("dotted key", "organiser.overlap = \"rebase\"\n"),
        ("inline table", "organiser = { overlap = \"rebase\" }\n"),
    ];
    for (name, toml) in forms {
        let e = second_claim(toml, &["core/**"], &["core/x.rs"]);
        assert!(
            matches!(e, Err(ToolError::FilesOverlap { .. })),
            "{name}: {e:?}"
        );
    }
}

#[test]
fn a_setting_past_two_megabytes_of_comments_is_still_read() {
    let mut toml = String::from("[project]\nname = \"kiln\"\n");
    for _ in 0..50_000 {
        toml.push_str("# padding padding padding padding padding padding\n");
    }
    toml.push_str(REBASE);
    assert!(toml.len() > 2_000_000);
    assert!(meets(&toml, &["core/**"], &["core/x.rs"]));
}

#[test]
fn a_hive_toml_that_is_not_utf8_refuses_even_with_the_setting_on_its_own_line() {
    let mut bytes = REBASE.as_bytes().to_vec();
    bytes.extend_from_slice(&[0xc3, 0x28, 0xff]);
    let p = project_bytes("not-utf8", &bytes);
    let a = p.add(&["core/**"]);
    let b = p.add(&["core/x.rs"]);
    p.claim(&a).unwrap();
    assert!(p.claim(&b).is_err());
}

// ---- serial_files as written --------------------------------------------------------------

#[test]
fn empty_or_separator_only_serial_lists_make_nothing_serial() {
    for list in ["", " , ,  ", ","] {
        let toml = format!("[project]\nname = \"kiln\"\nserial_files = \"{list}\"\n{REBASE}");
        let p = project("serial-empty", &toml);
        let a = p.add(&["Cargo.lock"]);
        let b = p.add(&["Cargo.lock"]);
        p.claim(&a).unwrap();
        // Same file, but nothing says it is serial: the overlap is only a warning.
        p.claim(&b).unwrap_or_else(|e| panic!("{list:?}: {e}"));
    }
}

#[test]
fn an_unquoted_single_serial_entry_is_read() {
    let toml = format!("[project]\nname = \"kiln\"\nserial_files = Cargo.lock\n{REBASE}");
    let p = project("serial-unquoted", &toml);
    let a = p.add(&["Cargo.lock"]);
    let b = p.add(&["Cargo.lock"]);
    p.claim(&a).unwrap();
    assert!(serial_refused(&p.claim(&b).unwrap_err()));
}

#[test]
fn a_toml_array_for_serial_files_still_runs_its_entries_alone() {
    // Valid TOML, and the natural way to write a list. The docs say a comma-separated string;
    // an array must not silently drop the protection.
    let toml = format!(
        "[project]\nname = \"kiln\"\nserial_files = [\"app/Cargo.toml\", \"Cargo.lock\"]\n{REBASE}"
    );
    let e = second_claim(&toml, &["Cargo.lock"], &["app/Cargo.toml"]);
    assert!(e.is_serial_refusal(), "array form lost serial files: {e:?}");
}

#[test]
fn spacing_and_order_do_not_change_which_files_are_serial() {
    for list in [
        "Cargo.lock,,app/Cargo.toml",
        "  app/Cargo.toml ,Cargo.lock  ",
        "./Cargo.lock, app/Cargo.toml",
        "app/Cargo.toml, Cargo.lock, Cargo.lock",
    ] {
        let toml = format!("[project]\nname = \"kiln\"\nserial_files = \"{list}\"\n{REBASE}");
        let e = second_claim(&toml, &["Cargo.lock"], &["app/Cargo.toml"]);
        assert!(e.is_serial_refusal(), "{list:?}");
    }
}

#[test]
fn a_directory_entry_makes_everything_under_it_serial() {
    let toml = format!("[project]\nname = \"kiln\"\nserial_files = \"docs\"\n{REBASE}");
    let e = second_claim(&toml, &["docs/a.md"], &["docs/b.md"]);
    assert!(e.is_serial_refusal());
    let e = second_claim(&toml, &["docs/a/b/c.md"], &["docs/z.md"]);
    assert!(e.is_serial_refusal());
}

#[test]
fn a_glob_entry_covers_what_it_reaches_and_no_more() {
    let toml = format!("[project]\nname = \"kiln\"\nserial_files = \"app/**\"\n{REBASE}");
    assert!(second_claim(&toml, &["app/x.rs"], &["app/y/z.rs"]).is_serial_refusal());
    assert!(second_claim(&toml, &["app/x.rs"], &["core/y.rs"]).is_ok());
}

#[test]
fn a_double_star_serial_entry_makes_every_file_task_run_alone() {
    let toml = format!("[project]\nname = \"kiln\"\nserial_files = \"**\"\n{REBASE}");
    assert!(second_claim(&toml, &["core/**"], &["free/x.rs"]).is_serial_refusal());
}

#[test]
fn non_ascii_serial_entries_match_their_files() {
    let toml = format!("[project]\nname = \"kiln\"\nserial_files = \"données/*.csv\"\n{REBASE}");
    assert!(second_claim(&toml, &["données/a.csv"], &["données/b.csv"]).is_serial_refusal());
    assert!(second_claim(&toml, &["données/a.csv"], &["donnees/b.csv"]).is_ok());
}

#[test]
fn a_serial_entry_with_a_space_in_its_name_matches() {
    let toml = format!("[project]\nname = \"kiln\"\nserial_files = \"my dir/lock file\"\n{REBASE}");
    assert!(second_claim(&toml, &["my dir/lock file"], &["my dir/lock file"]).is_serial_refusal());
}

// ---- patterns, as the overlap check compares them -------------------------------------

#[test]
fn file_patterns_meet_as_their_paths_would() {
    let cases: &[(&str, &str, bool)] = &[
        ("./core/api.rs", "core/**", true),
        ("core/", "core/x.rs", true),
        ("core/api.rs", "core/api.rs.bak", false),
        ("core/*.rs", "core/sub/x.rs", false),
        ("core/**/x.rs", "core/x.rs", true),
        ("**/mod.rs", "store/mod.rs", true),
        ("café/x.rs", "café/**", true),
        ("my dir/x.rs", "my dir/*.rs", true),
        ("app/[id]/page.tsx", "app/[slug]/page.tsx", true),
        ("app/[id]/page.tsx", "app/x/other.tsx", false),
        ("docs/a?.md", "docs/ab.md", true),
        ("a/{b,c}.rs", "a/d.rs", false),
        ("a/{b,c}.rs", "a/c.rs", true),
        ("core/[", "core/x.rs", true),
        ("*", "core/x.rs", false),
        ("a*b", "ab", true),
        ("src/x.rs", "src/y.rs", false),
        ("src/*/x.rs", "src/a/b/x.rs", false),
        ("docs", "docs/a.md", true),
        ("docs/a.md", "docs", true),
        ("**", "anything/at/all.rs", true),
    ];
    let mut wrong = vec![];
    for (a, b, want) in cases {
        // The order must not matter either.
        for (r, q) in [(a, b), (b, a)] {
            let got = meets(REBASE, &[r], &[q]);
            if got != *want {
                wrong.push(format!("{r:?} vs {q:?}: want {want}, got {got}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn an_empty_or_blank_file_entry_meets_nothing() {
    assert!(!meets(REBASE, &["core/**"], &[""]));
    assert!(!meets(REBASE, &[""], &["core/**"]));
    assert!(!meets(REBASE, &["   "], &["core/**"]));
}

#[test]
fn a_task_with_several_patterns_lists_the_ones_that_meet() {
    let p = project("several", REBASE);
    let r = p.add(&["core/**", "docs/*.md"]);
    let q = p.add(&["core/api.rs", "free/**", "docs/readme.md"]);
    p.claim(&r).unwrap();
    let overlaps = p.overlaps();
    // The running task's patterns that meet the planned one's: `free/**` meets nothing.
    assert_eq!(
        overlaps[&q],
        [Overlap {
            task: r,
            files: vec!["core/**".into(), "docs/*.md".into()],
        }]
    );
}

// ---- Windows (this PC): case and separators ---------------------------------------------

#[cfg(windows)]
#[test]
fn a_serial_file_named_in_another_case_is_still_the_same_file() {
    // Windows finds `cargo.lock` and `Cargo.lock` at the same place.
    let toml = format!("[project]\nname = \"kiln\"\nserial_files = \"Cargo.lock\"\n{REBASE}");
    let e = second_claim(&toml, &["Cargo.lock"], &["cargo.lock"]);
    assert!(e.is_serial_refusal(), "{e:?}");
}

#[cfg(windows)]
#[test]
fn a_file_pattern_in_another_case_still_overlaps_on_windows() {
    assert!(meets(REBASE, &["core/**"], &["Core/API.rs"]));
}

#[cfg(windows)]
#[test]
fn a_backslash_path_meets_its_forward_slash_twin() {
    let toml = format!("[project]\nname = \"kiln\"\nserial_files = \"app/Cargo.lock\"\n{REBASE}");
    let e = second_claim(&toml, &["app\\Cargo.lock"], &["app/Cargo.lock"]);
    assert!(e.is_serial_refusal(), "{e:?}");
}
