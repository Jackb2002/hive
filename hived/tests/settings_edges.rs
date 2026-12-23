//! T45 edge tests: odd spellings in `hive.toml` under the presets, what hived and the gate read
//! back, the settings screen's conflict, discard and message paths (run in node, like
//! settings_presets.rs), concurrent saves and OS errors. Every file is in a temp folder; nothing
//! touches `~/.hive`, port 7473 or other worktrees.

use hived::http::Store;
use hived::model::Level;
use hived::settings::{self, Settings, SettingsError};
use hived::store::SqliteStore;
use hived::tools::{
    AddTaskInput, ClaimTaskInput, DecideAction, DecideInput, Decision, HiveTools, MoveTaskInput,
    ToolError,
};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

const ROLES: &str = "product, architect, designer, developer, tester, reviewer, analyst, writer";

/// A project's own file, as settings_presets.rs has it.
const MINE: &str = r#"# mine
[project]
name = "kiln"
spec = "docs/SPEC.md"
serial_files = "Cargo.toml"

[checks]
on_edit = "cargo fmt"
on_stop = ""
max_stop_retries = 5

[organiser]
max_children = 1
"#;

/// A temp folder, removed on drop (read-only files are made writable first).
struct Dir(PathBuf);

impl Dir {
    fn new(tag: &str) -> Dir {
        static N: AtomicUsize = AtomicUsize::new(0);
        let d = std::env::temp_dir().join(format!(
            "hived-edges-{tag}-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Dir(d)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Dir {
    // Windows only needs the file writable again to delete it; the folder is a temp one.
    #[allow(clippy::permissions_set_readonly_false)]
    fn drop(&mut self) {
        if let Ok(entries) = std::fs::read_dir(&self.0) {
            for e in entries.flatten() {
                if let Ok(m) = e.metadata() {
                    let mut p = m.permissions();
                    if p.readonly() {
                        p.set_readonly(false);
                        let _ = std::fs::set_permissions(e.path(), p);
                    }
                }
            }
        }
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The Autonomous preset's values outside `[project]` and `[checks]`.
fn autonomous() -> BTreeMap<String, String> {
    let p = settings::presets()
        .into_iter()
        .find(|p| p.name == "autonomous")
        .unwrap();
    settings::values(&p.toml)
        .into_iter()
        .filter(|(k, _)| !k.starts_with("project.") && !k.starts_with("checks."))
        .collect()
}

fn map(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

// ---------- odd spellings ----------

#[test]
fn single_quotes_and_comments_keep_their_place_when_autonomous_is_written_over_them() {
    let odd = "[project]\nname = 'kiln'   # the name\n\n[checks]\non_stop = 'cargo test'\n\n[organiser]\nconveyor = 'off' # keep off until the spec is done\nautonomy = 'Hands-off'\npush_after_merge = yes\nmax_children=2\n";
    let out = settings::set_values(odd, &autonomous()).unwrap();
    let got = settings::values(&out);
    assert_eq!(got["organiser.conveyor"], "on", "{out}");
    assert_eq!(got["organiser.autonomy"], "hands-off", "{out}");
    assert_eq!(got["organiser.push_after_merge"], "yes", "{out}");
    assert_eq!(got["organiser.max_children"], "4", "{out}");
    assert_eq!(got["project.name"], "kiln", "{out}");
    assert_eq!(got["checks.on_stop"], "cargo test", "{out}");
    assert!(
        out.contains("conveyor = \"on\" # keep off until the spec is done"),
        "the comment stayed beside the value: {out}"
    );
}

#[test]
fn a_bom_crlf_single_quoted_file_reads_and_leaving_autonomous_writes_back() {
    let text = "\u{feff}[organiser]\r\nconveyor = 'on'\r\nautonomy = 'hands-off'\r\n";
    assert_eq!(settings::values(text)["organiser.conveyor"], "on");
    let out = settings::set_values(text, &map(&[("organiser.conveyor", "off")])).unwrap();
    assert!(out.starts_with('\u{feff}'), "BOM kept: {out:?}");
    assert_eq!(settings::values(&out)["organiser.conveyor"], "off");
}

#[test]
fn a_file_with_no_organiser_section_gets_one_and_the_preset_reads_back() {
    let text = "[project]\nname = \"kiln\"\n\n[checks]\non_stop = \"cargo test\"\n";
    let out = settings::set_values(text, &autonomous()).unwrap();
    assert_eq!(out.matches("[organiser]").count(), 1, "{out}");
    assert_eq!(settings::values(&out)["organiser.conveyor"], "on", "{out}");
}

#[test]
fn a_second_organiser_section_is_read_first_wins_and_leaving_turns_conveyor_off() {
    let text = "[organiser]\nmax_children = 1\n\n[workflow]\nneeds_you = \"every-merge\"\n\n[organiser]\nconveyor = \"on\"\nautonomy = \"hands-off\"\n";
    assert_eq!(settings::values(text)["organiser.conveyor"], "on");
    let out = settings::set_values(text, &map(&[("organiser.conveyor", "off")])).unwrap();
    assert_eq!(
        settings::values(&out)["organiser.conveyor"],
        "off",
        "what hived reads (first wins): {out}"
    );
}

#[test]
fn duplicate_conveyor_lines_in_one_section_leave_the_first_one_deciding() {
    let text = "[organiser]\nconveyor = \"on\"\nconveyor = \"off\"\n";
    assert_eq!(settings::values(text)["organiser.conveyor"], "on");
    let out = settings::set_values(text, &map(&[("organiser.conveyor", "off")])).unwrap();
    assert_eq!(settings::values(&out)["organiser.conveyor"], "off", "{out}");
}

#[test]
fn a_conveyor_key_under_another_section_is_not_the_organisers() {
    let text = "[other]\nconveyor = \"on\"\n";
    let out = settings::set_values(text, &autonomous()).unwrap();
    let got = settings::values(&out);
    assert_eq!(got["other.conveyor"], "on");
    assert_eq!(got["organiser.conveyor"], "on");
}

#[test]
fn an_unterminated_quote_is_ignored_and_a_new_line_is_written() {
    let text = "[organiser]\nconveyor = \"on\n";
    assert!(!settings::values(text).contains_key("organiser.conveyor"));
    let out = settings::set_values(text, &map(&[("organiser.conveyor", "off")])).unwrap();
    assert_eq!(settings::values(&out)["organiser.conveyor"], "off", "{out}");
}

#[test]
fn nasty_values_round_trip_through_a_save() {
    for v in [
        "a\\",
        "say \"hi\" # not a comment",
        "it's",
        "  padded  ",
        "ünïcode ✓",
        "tab\there",
        "x'y\"z\\",
    ] {
        let out = settings::set_values(MINE, &map(&[("checks.on_stop", v)])).unwrap();
        assert_eq!(settings::values(&out)["checks.on_stop"], v, "{out}");
    }
}

#[test]
fn a_whitespace_only_check_is_read_as_a_check_by_hived() {
    let out = settings::set_values(MINE, &map(&[("checks.on_stop", "   ")])).unwrap();
    assert_eq!(settings::values(&out)["checks.on_stop"], "   ");
}

#[test]
fn a_huge_check_and_a_long_file_still_round_trip() {
    let big = "x".repeat(2_000_000);
    let out = settings::set_values(MINE, &map(&[("checks.on_stop", &big)])).unwrap();
    assert_eq!(settings::values(&out)["checks.on_stop"], big);

    let mut long = String::from("[organiser]\n");
    for i in 0..30_000 {
        long.push_str(&format!("n{i} = {i}\n"));
    }
    let out = settings::set_values(&long, &autonomous()).unwrap();
    let got = settings::values(&out);
    assert_eq!(got["organiser.conveyor"], "on");
    assert_eq!(got["organiser.n29999"], "29999");
}

// ---------- the gate's reader ----------

/// Git Bash, the shell the hooks run under. On Windows a bare `bash` can be WSL's (System32 is
/// searched first), so this takes the first `bash.exe` on PATH outside System32 and WindowsApps.
fn git_bash() -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|d| d.join("bash.exe"))
        .find(|p| {
            p.is_file()
                && !p.to_string_lossy().to_lowercase().contains("system32")
                && !p.to_string_lossy().to_lowercase().contains("windowsapps")
        })
        .or_else(|| {
            // Not Windows: plain bash on PATH.
            if cfg!(windows) {
                None
            } else {
                Some(PathBuf::from("bash"))
            }
        })
}

/// What scripts/lib.sh's `hive_get` reads for `key`, from a `hive.toml` in a temp folder. None
/// when bash can't run here.
fn gate_reads(dir: &Dir, toml: &str, key: &str) -> Option<String> {
    let lib = Path::new(env!("CARGO_MANIFEST_DIR")).join("../scripts/lib.sh");
    let fwd = |p: &Path| p.to_string_lossy().replace('\\', "/");
    std::fs::write(dir.path().join("hive.toml"), toml).unwrap();
    let out = Command::new(git_bash()?)
        .env("CLAUDE_PROJECT_DIR", fwd(dir.path()))
        .env("HIVE_LIB", fwd(&lib))
        .env("HIVE_KEY", key)
        .args(["-c", r#"source "$HIVE_LIB" && hive_get "$HIVE_KEY""#])
        .output()
        .ok()?;
    if !out.status.success() {
        return Some(format!(
            "<bash failed: {}>",
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    Some(
        String::from_utf8_lossy(&out.stdout)
            .trim_end_matches(['\r', '\n'])
            .to_string(),
    )
}

#[test]
fn the_gate_reads_a_double_quoted_check_hived_reads() {
    let dir = Dir::new("gate-dq");
    let toml = "[checks]\non_stop = \"cargo test\" # the lint and tests\n";
    assert_eq!(settings::values(toml)["checks.on_stop"], "cargo test");
    let Some(got) = gate_reads(&dir, toml, "on_stop") else {
        eprintln!("skipped: bash isn't available");
        return;
    };
    assert_eq!(got, "cargo test");
}

// ---------- hived's own reading, through the store ----------

// Fields drop in order: the store first, so its database file is closed before the folder goes.
struct Kiln {
    org: SqliteStore,
    root: PathBuf,
    _dir: Dir,
}

fn kiln(tag: &str, toml: &str) -> Kiln {
    let dir = Dir::new(tag);
    let root = dir.path().join("repo");
    std::fs::create_dir_all(&root).unwrap();
    let init = Command::new("git")
        .arg("-C")
        .arg(&root)
        .args(["init", "-q"])
        .status()
        .unwrap();
    assert!(init.success());
    std::fs::write(root.join("hive.toml"), toml).unwrap();
    let org = SqliteStore::open(&dir.path().join("hive.db"))
        .unwrap()
        .with_project("kiln")
        .with_session("s-org");
    org.register_project("kiln", &root.to_string_lossy(), toml)
        .unwrap();
    Kiln {
        org,
        root,
        _dir: dir,
    }
}

#[test]
fn hived_reads_an_unknown_autonomy_spelling_as_careful() {
    let k = kiln(
        "spelled",
        "[project]\nname = \"kiln\"\n[organiser]\nconveyor = \"on\"\nautonomy = \"Hands-off\"\n",
    );
    let c = k.org.conveyor("kiln").unwrap();
    assert!(c.on);
    assert_eq!(c.autonomy, Some(hived::model::Autonomy::Careful));
}

#[test]
fn leaving_autonomous_by_save_turns_conveyor_off_for_hived() {
    let text = settings::set_values(MINE, &autonomous()).unwrap();
    let k = kiln("leave", &text);
    let path = k.root.join("hive.toml");
    for name in ["prototype", "careful", "ui-heavy"] {
        assert!(k.org.conveyor("kiln").unwrap().on, "before {name}");
        let p = settings::presets()
            .into_iter()
            .find(|p| p.name == name)
            .unwrap();
        let chosen: BTreeMap<String, String> = settings::values(&p.toml)
            .into_iter()
            .filter(|(k, _)| !k.starts_with("project.") && !k.starts_with("checks."))
            .collect();
        let etag = settings::load(&path).unwrap().etag;
        settings::save(&path, &chosen, &etag).unwrap();
        assert!(
            !k.org.conveyor("kiln").unwrap().on,
            "hived still reads conveyor on after {name}"
        );
        // Back to Autonomous for the next one.
        let etag = settings::load(&path).unwrap().etag;
        settings::save(&path, &autonomous(), &etag).unwrap();
    }
}

// ---------- a manual check, under the preset's `failures` ----------

fn add_with(k: &Kiln, title: &str, done: &[&str]) -> String {
    let n = k.org.list_tasks(Default::default()).unwrap().len();
    k.org
        .add_task(AddTaskInput {
            title: title.into(),
            files: vec![format!("{title}{n}/**")],
            done_when: done.iter().map(|s| s.to_string()).collect(),
            ..Default::default()
        })
        .unwrap()
        .task
        .id
}

fn built(k: &Kiln, id: &str) {
    let child = SqliteStore::open(&k.root.parent().unwrap().join("hive.db"))
        .unwrap()
        .with_project("kiln")
        .with_session(format!("s-{id}"));
    child
        .claim_task(ClaimTaskInput {
            id: id.into(),
            agent: "implementer".into(),
            level: Level::Senior,
            branch: format!("wt/{id}"),
        })
        .unwrap();
    for (to, reason) in [
        (hived::model::Stage::Verifying, None),
        (hived::model::Stage::NeedsYou, Some("merge")),
    ] {
        child
            .move_task(MoveTaskInput {
                id: id.into(),
                to,
                reason: reason.map(String::from),
            })
            .unwrap();
    }
}

fn rate_low_then_merge(k: &Kiln, id: &str) -> Result<Decision, ToolError> {
    let input = |action| DecideInput {
        action,
        reason: "checked".into(),
        task: Some(id.into()),
        question: None,
        item: None,
        text: None,
        risk: None,
        asks: None,
    };
    k.org
        .decide(DecideInput {
            risk: Some(hived::model::Risk::Low),
            ..input(DecideAction::Rate)
        })
        .unwrap();
    k.org.decide(input(DecideAction::Merge))
}

#[test]
fn the_exact_manual_prefix_still_stops_a_merge_under_failures() {
    let k = kiln(
        "manual-exact",
        &settings::set_values(MINE, &autonomous()).unwrap(),
    );
    let id = add_with(&k, "exact", &["tests pass", "Manual check: open the menu"]);
    built(&k, &id);
    let e = rate_low_then_merge(&k, &id).err().map(|e| e.to_string());
    assert!(
        e.as_deref()
            .is_some_and(|e| e.contains("unticked manual check")),
        "{e:?}"
    );
}

// ---------- concurrency and OS errors ----------

#[test]
fn of_eight_concurrent_saves_on_one_etag_exactly_one_lands() {
    let dir = Dir::new("race-one");
    let path = dir.path().join("hive.toml");
    std::fs::write(&path, MINE).unwrap();
    let etag0 = settings::etag(MINE);
    let results: Vec<Result<(), bool>> = std::thread::scope(|s| {
        let handles: Vec<_> = (0..8)
            .map(|i| {
                let path = path.clone();
                let etag0 = etag0.clone();
                s.spawn(move || {
                    let value = format!("{}", i + 2);
                    settings::save(&path, &map(&[("organiser.max_children", &value)]), &etag0)
                        .map(|_| ())
                        .map_err(|e| matches!(e, SettingsError::Conflict))
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });
    let ok = results.iter().filter(|r| r.is_ok()).count();
    let conflicts = results.iter().filter(|r| **r == Err(true)).count();
    assert_eq!(ok, 1, "{results:?}");
    assert_eq!(conflicts, 7, "{results:?}");
}

#[test]
fn of_eight_concurrent_saves_that_retry_all_land() {
    let dir = Dir::new("race-all");
    let path = dir.path().join("hive.toml");
    std::fs::write(&path, MINE).unwrap();
    std::thread::scope(|s| {
        for i in 0..8 {
            let path = path.clone();
            s.spawn(move || {
                loop {
                    let now = settings::load(&path).unwrap();
                    let key = format!("workflow.k{i}");
                    match settings::save(&path, &map(&[(&key, "yes")]), &now.etag) {
                        Ok(_) => break,
                        Err(SettingsError::Conflict) => continue,
                        Err(e) => panic!("{e}"),
                    }
                }
            });
        }
    });
    let got = settings::values(&std::fs::read_to_string(&path).unwrap());
    for i in 0..8 {
        assert_eq!(
            got.get(&format!("workflow.k{i}")).map(String::as_str),
            Some("yes")
        );
    }
}

// Windows only: elsewhere a rename over the file needs the folder's permission, not the file's.
#[cfg(windows)]
#[test]
fn a_read_only_hive_toml_is_refused_and_left_alone() {
    let dir = Dir::new("readonly");
    let path = dir.path().join("hive.toml");
    std::fs::write(&path, MINE).unwrap();
    let mut perm = std::fs::metadata(&path).unwrap().permissions();
    perm.set_readonly(true);
    std::fs::set_permissions(&path, perm).unwrap();
    let r = settings::save(&path, &autonomous(), &settings::etag(MINE));
    assert!(matches!(r, Err(SettingsError::Io(_))), "{r:?}");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), MINE);
    let leftovers: Vec<_> = std::fs::read_dir(dir.path())
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with(".tmp"))
        .collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");
}

#[test]
fn a_hive_toml_that_is_a_folder_is_an_io_error() {
    let dir = Dir::new("is-dir");
    let path = dir.path().join("hive.toml");
    std::fs::create_dir(&path).unwrap();
    assert!(matches!(settings::load(&path), Err(SettingsError::Io(_))));
    let r = settings::save(&path, &autonomous(), &settings::etag(""));
    assert!(matches!(r, Err(SettingsError::Io(_))), "{r:?}");
}

#[test]
fn a_missing_hive_toml_is_made_by_the_preset_and_a_newline_value_is_refused() {
    let dir = Dir::new("missing");
    let path = dir.path().join("hive.toml");
    let empty = settings::load(&path).unwrap();
    assert_eq!(empty.toml, "");
    let (now, changed) = settings::save(&path, &autonomous(), &empty.etag).unwrap();
    assert!(!changed.is_empty());
    assert_eq!(now.values["organiser.conveyor"], "on");

    let before = std::fs::read_to_string(&path).unwrap();
    let r = settings::save(&path, &map(&[("checks.on_stop", "a\nb")]), &now.etag);
    assert!(matches!(r, Err(SettingsError::BadInput(_))), "{r:?}");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
}

#[test]
fn saving_the_same_values_again_writes_nothing() {
    let dir = Dir::new("same");
    let path = dir.path().join("hive.toml");
    let text = settings::set_values(MINE, &autonomous()).unwrap();
    std::fs::write(&path, &text).unwrap();
    let etag = settings::load(&path).unwrap().etag;
    let (_, changed) = settings::save(&path, &autonomous(), &etag).unwrap();
    assert!(changed.is_empty());
    assert_eq!(settings::load(&path).unwrap().etag, etag);
}

// ---------- the settings screen, in node ----------

const HARNESS: &str = r##"
"use strict";
const fs = require("fs"), vm = require("vm");
const [dashboard, inputFile] = process.argv.slice(2);
const input = JSON.parse(fs.readFileSync(inputFile, "utf8"));

class Node {
  constructor(tag) {
    this.tag = tag; this.children = []; this.attrs = {}; this.on = {}; this.dataset = {};
    this.className = ""; this.hidden = false; this.style = {};
    this.classList = { add() {}, remove() {}, toggle() {}, contains: () => false };
  }
  append(...kids) { this.children.push(...kids); }
  replaceChildren(...kids) { this.children = [...kids]; }
  setAttribute(k, v) { this.attrs[k] = v; if (k === "hidden") this.hidden = true; }
  addEventListener(k, f) { this.on[k] = f; }
  closest() { return new Node("div"); }
  querySelector() { return new Node("span"); }
  set textContent(t) { this.children = [String(t)]; }
  get textContent() { return this.hidden ? "" : this.children.map((c) => (typeof c === "string" ? c : c.textContent)).join(" "); }
}
const walk = (n, test) => {
  if (test(n)) return n;
  for (const c of n.children) if (typeof c !== "string") { const f = walk(c, test); if (f) return f; }
  return null;
};
const fixed = Object.fromEntries(["main", "crumb", "summary", "live", "scrim"].map((id) => [id, new Node("div")]));
const byId = (id) => walk(fixed.main, (n) => n.attrs.id === id) || fixed[id] || null;
const text = (id) => { const n = byId(id); return n ? n.textContent : ""; };
const allText = () => fixed.main.textContent;
const press = (label) => {
  const b = walk(fixed.main, (n) => n.tag === "button" && n.textContent === label);
  if (!b) throw new Error(`no button “${label}”`);
  if (b.attrs.disabled !== undefined) throw new Error(`button “${label}” is disabled`);
  b.on.click();
};

let current = null;
const puts = [];
const putReplies = [];
const reply = (status, body) => Promise.resolve({ ok: status < 400, status, statusText: "", json: async () => body });
const context = {
  console: { error: console.error, warn: console.error, info: console.error, log: console.error },
  Node, URLSearchParams, URL, Headers, Response,
  document: {
    // Ids the settings screen doesn't draw (the banner, say) get an empty stand-in.
    getElementById: (id) => byId(id) || new Node("div"),
    createElement: (tag) => new Node(tag),
    querySelector: () => null, querySelectorAll: () => [], addEventListener() {},
    body: new Node("body"), head: new Node("head"), activeElement: null, title: "",
  },
  location: { hash: "", search: "", origin: "http://x", href: "http://x/" },
  localStorage: { getItem: () => null, setItem() {} },
  setTimeout: () => 0, clearTimeout() {}, setInterval: () => 0, clearInterval() {},
  fetch: (url, init) => {
    const method = (init && init.method) || "GET";
    if (url === "/api/presets") return reply(200, input.presets);
    if (method === "PUT") {
      puts.push({ url, ...JSON.parse(init.body) });
      const [status, body] = putReplies.shift() || [200, current];
      return reply(status, body);
    }
    if (url.endsWith("/settings")) return reply(200, current);
    return reply(404, { error: "not in this harness" });
  },
  addEventListener() {},
};
context.window = context;
vm.createContext(context);
// As index.html does: timeline.js first, which dashboard.js uses.
vm.runInContext(fs.readFileSync(dashboard.replace(/dashboard\.js$/, "timeline.js"), "utf8"), context, { filename: "timeline.js" });
vm.runInContext(fs.readFileSync(dashboard, "utf8"), context, { filename: "dashboard.js" });
const run = (code) => vm.runInContext(code, context);
const settle = async () => { for (let i = 0; i < 50; i++) await new Promise((r) => setImmediate(r)); };
const snap = () => run(`({ form: { ...S.settings.form }, orig: { ...S.settings.orig }, msg: S.settings.msg ? S.settings.msg.text : "", conflict: !!S.settings.conflict, loading: !!S.settings.loading, changed: changedKeys(S.settings) })`);
async function open(file) {
  current = file;
  run(`S.route = { view: "settings" }; S.mode = "settings"; S.name = "kiln";`);
  await run("loadSettings()");
  await settle();
}
const apply = (name) => run(`S.settings.preset = ${JSON.stringify(name)}; applyPreset();`);
const setForm = (k, v) => run(`setForm(${JSON.stringify(k)}, ${JSON.stringify(v)}, true)`);
const hasButton = (label) => walk(fixed.main, (n) => n.tag === "button" && n.textContent === label) !== null;

(async () => {
  const out = {};

  // Fill twice without saving: the form is the last fill, and its message says what it did.
  await open(input.files.A);
  apply("careful");
  apply("careful");
  out.twice = await snap();

  // Discard after filling: back to the saved form, nothing sent.
  await open(input.files.A);
  apply("autonomous");
  const putsBeforeDiscard = puts.length;
  press("Discard");
  out.discard = { ...(await snap()), putsSent: puts.length - putsBeforeDiscard };

  // A 409, then "keep my changes" against the new file, then Save.
  await open(input.files.A);
  apply("autonomous");
  putReplies.push([409, { error: "hive.toml changed since it was read: read it again and redo the change" }]);
  press("Save");
  await settle();
  out.conflict = { ...(await snap()), keepButton: hasButton("Load the new file, keep my changes") };
  current = input.files.B;
  press("Load the new file, keep my changes");
  await settle();
  out.kept = await snap();
  press("Save");
  await settle();
  out.resaved = { body: puts[puts.length - 1] };

  // Conveyor was off when the page loaded; by Save the file has become Autonomous. Filling
  // Careful, then keeping my changes, must still turn it off.
  await open(input.files.A);
  apply("careful");
  putReplies.push([409, { error: "hive.toml changed since it was read" }]);
  press("Save");
  await settle();
  current = input.files.autonomous;
  press("Load the new file, keep my changes");
  await settle();
  press("Save");
  await settle();
  out.leftInConflict = { body: puts[puts.length - 1], savedMsg: (await snap()).msg };

  // The message under each change, true for the form's values.
  const msgs = {};
  await open(input.files.A);
  apply("autonomous"); msgs.base = text("unasked");
  setForm("organiser.push_after_merge", "no"); msgs.noPush = text("unasked");
  setForm("organiser.archive_after_merge", "no"); msgs.noPushNoArchive = text("unasked");
  apply("autonomous"); setForm("workflow.needs_you", "every-merge"); msgs.everyMerge = text("unasked");
  apply("autonomous"); setForm("workflow.approve_plans", "yes"); msgs.plansYes = text("unasked");
  apply("autonomous"); setForm("organiser.autonomy", "balanced"); msgs.balanced = text("unasked");
  apply("autonomous"); setForm("organiser.conveyor", "off"); msgs.conveyorOff = text("unasked");
  out.msgs = msgs;

  // Spellings hived doesn't know.
  await open(input.files.needsCap);
  out.needsCap = { unasked: text("unasked") };
  await open(input.files.handsCap);
  out.handsCap = { unasked: text("unasked") };

  // A project's own role that the preset doesn't list.
  await open(input.files.roles);
  out.roles = { before: await snap(), unknownLine: allText().includes("Also enabled, unknown to hive: auditor") };
  apply("autonomous");
  out.roles.after = { ...(await snap()), unknownLine: allText().includes("Also enabled, unknown to hive: auditor") };

  process.stdout.write(JSON.stringify(out));
})().catch((e) => {
  process.stderr.write(String((e && e.stack) || e));
  process.exit(1);
});
"##;

static SCREEN: OnceLock<Option<Value>> = OnceLock::new();

fn screen() -> Option<&'static Value> {
    SCREEN.get_or_init(run_screen).as_ref()
}

fn run_screen() -> Option<Value> {
    if Command::new("node").arg("--version").output().is_err() {
        eprintln!("skipped: node isn't on PATH, so dashboard.js can't be run here");
        return None;
    }
    let dir = Dir::new("screen");
    let harness = dir.path().join("harness.js");
    std::fs::write(&harness, HARNESS).unwrap();

    let b_text = settings::set_values(
        MINE,
        &map(&[
            ("checks.on_edit", "cargo fmt --all"),
            ("organiser.max_children", "5"),
        ]),
    )
    .unwrap();
    let files = json!({
        "A": Settings::from_text(MINE.to_string()),
        "B": Settings::from_text(b_text),
        "autonomous": Settings::from_text(settings::set_values(MINE, &autonomous()).unwrap()),
        "needsCap": Settings::from_text(settings::set_values(MINE, &map(&[
            ("organiser.conveyor", "on"), ("organiser.autonomy", "hands-off"), ("workflow.needs_you", "Failures"),
        ])).unwrap()),
        "handsCap": Settings::from_text(settings::set_values(MINE, &map(&[
            ("organiser.conveyor", "on"), ("organiser.autonomy", "Hands-off"), ("workflow.needs_you", "failures"),
        ])).unwrap()),
        "roles": Settings::from_text(settings::set_values(MINE, &map(&[
            ("roles.enabled", "developer, auditor, tester"),
        ])).unwrap()),
    });
    let input = dir.path().join("input.json");
    std::fs::write(
        &input,
        json!({"presets": settings::presets(), "files": files}).to_string(),
    )
    .unwrap();

    let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets");
    let run = Command::new("node")
        .arg(&harness)
        .arg(assets.join("dashboard.js"))
        .arg(&input)
        .output()
        .unwrap();
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    Some(serde_json::from_slice(&run.stdout).unwrap())
}

fn form<'a>(snap: &'a Value, k: &str) -> &'a str {
    snap["form"][k].as_str().unwrap()
}

fn orig<'a>(snap: &'a Value, k: &str) -> &'a str {
    snap["orig"][k].as_str().unwrap()
}

#[test]
fn filling_twice_leaves_the_last_fill_in_the_form() {
    let Some(got) = screen() else { return };
    let t = &got["twice"];
    assert_eq!(form(t, "organiser.conveyor"), "off");
    assert_eq!(form(t, "organiser.autonomy"), "careful");
    assert_eq!(form(t, "organiser.push_after_merge"), "no");
    assert!(
        t["msg"].as_str().unwrap().ends_with("Review, then Save."),
        "{t}"
    );
}

#[test]
fn discard_after_filling_restores_the_saved_form_and_sends_nothing() {
    let Some(got) = screen() else { return };
    let d = &got["discard"];
    assert_eq!(d["form"], d["orig"]);
    assert_eq!(d["changed"], json!([]));
    assert_eq!(d["putsSent"], 0);
}

#[test]
fn a_409_then_keep_my_changes_saves_only_my_changes_against_the_new_file() {
    let Some(got) = screen() else { return };
    let c = &got["conflict"];
    assert_eq!(c["conflict"], true, "{c}");
    assert_eq!(c["keepButton"], true, "{c}");
    assert!(
        c["msg"].as_str().unwrap().contains("Nothing was saved"),
        "{c}"
    );

    let k = &got["kept"];
    assert_eq!(k["conflict"], false, "{k}");
    assert!(k["msg"].as_str().unwrap().contains("kept your"), "{k}");
    assert_eq!(form(k, "organiser.conveyor"), "on");
    assert_eq!(form(k, "organiser.max_children"), "4", "my change");
    assert_eq!(
        orig(k, "organiser.max_children"),
        "5",
        "their change, now the base"
    );
    assert_eq!(
        form(k, "checks.on_edit"),
        "cargo fmt --all",
        "their change, not mine"
    );

    let body = &got["resaved"]["body"];
    assert_eq!(
        body["etag"],
        settings::etag(
            &settings::set_values(
                MINE,
                &map(&[
                    ("checks.on_edit", "cargo fmt --all"),
                    ("organiser.max_children", "5"),
                ])
            )
            .unwrap()
        )
    );
    let values = body["values"].as_object().unwrap();
    assert!(values.contains_key("organiser.conveyor"), "{body}");
    assert_eq!(values["organiser.max_children"], json!(4), "{body}");
    assert!(
        !values.contains_key("checks.on_edit"),
        "their value is not sent back: {body}"
    );
}

#[test]
fn careful_filled_before_a_409_still_turns_a_now_autonomous_file_off() {
    let Some(got) = screen() else { return };
    let values = &got["leftInConflict"]["body"]["values"];
    assert_eq!(values["organiser.conveyor"], "off", "{values}");
    assert_eq!(values["organiser.autonomy"], "careful", "{values}");
    assert_eq!(values["organiser.push_after_merge"], "no", "{values}");
    let msg = got["leftInConflict"]["savedMsg"].as_str().unwrap();
    assert!(msg.contains("Commit that file"), "{msg}");
}

#[test]
fn the_unasked_line_follows_the_form_values() {
    let Some(got) = screen() else { return };
    let m = &got["msgs"];
    let base = m["base"].as_str().unwrap();
    assert!(
        base.contains("every task starts, is merged, is pushed and is archived without asking you"),
        "{base}"
    );
    assert!(
        base.contains("possible data loss, money, publishing, security"),
        "{base}"
    );

    let no_push = m["noPush"].as_str().unwrap();
    assert!(
        no_push.contains("starts, is merged and is archived without asking you"),
        "{no_push}"
    );
    assert!(!no_push.contains("pushed"), "{no_push}");

    let no_both = m["noPushNoArchive"].as_str().unwrap();
    assert!(
        no_both.contains("every task starts and is merged without asking you"),
        "{no_both}"
    );
    assert!(
        !no_both.contains("archived") && !no_both.contains("pushed"),
        "{no_both}"
    );

    let every = m["everyMerge"].as_str().unwrap();
    assert!(every.contains("You still approve each merge."), "{every}");
    assert!(!every.contains("is merged"), "{every}");

    assert!(
        m["plansYes"]
            .as_str()
            .unwrap()
            .contains("You still approve each plan.")
    );
    assert_eq!(m["balanced"], "");
    assert_eq!(m["conveyorOff"], "");
}

#[test]
fn a_spelling_hived_doesnt_know_asks_as_hived_does() {
    let Some(got) = screen() else { return };
    // needs_you "Failures": hived's merges_ask is true, so the form must not say merges are unasked.
    let n = got["needsCap"]["unasked"].as_str().unwrap();
    assert!(n.contains("You still approve each merge."), "{n}");
    // autonomy "Hands-off": hived reads careful, so the form must not promise hands-off runs.
    assert_eq!(got["handsCap"]["unasked"], "");
}

#[test]
fn a_projects_own_role_is_replaced_by_the_preset_list() {
    let Some(got) = screen() else { return };
    let r = &got["roles"];
    assert!(
        r["before"]["form"]["roles.enabled"]
            .as_str()
            .unwrap()
            .contains("auditor")
    );
    assert_eq!(r["unknownLine"], true, "{r}");
    assert_eq!(r["after"]["form"]["roles.enabled"], ROLES);
    // Finding (low): the preset replaces the project's unknown role without saying so. (The
    // raw hive.toml text on the screen still names it until Save, which is right.)
    assert_eq!(r["after"]["unknownLine"], false);
    assert!(
        !r["after"]["msg"].as_str().unwrap().contains("auditor"),
        "{r}"
    );
}
