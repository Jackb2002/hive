//! T45: the presets' values, leaving Autonomous for each of the others, and what the settings
//! screen does with them. The screen's part runs the real `dashboard.js` and `demo.js` in node
//! with a small stand-in DOM; it is skipped, saying so, where node isn't on PATH.

use hived::settings::{self, Preset};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;

const ROLES: &str = "product, architect, designer, developer, tester, reviewer, analyst, writer";
const OTHERS: [&str; 3] = ["prototype", "careful", "ui-heavy"];

/// A project's own file: its name, checks and file lists are no preset's business.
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

fn preset(name: &str) -> Preset {
    settings::presets()
        .into_iter()
        .find(|p| p.name == name)
        .unwrap()
}

/// A preset's lines outside `[project]` and `[checks]`.
fn chosen(name: &str) -> BTreeMap<String, String> {
    settings::values(&preset(name).toml)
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

#[test]
fn every_preset_has_exactly_these_values() {
    let off = [
        ("organiser.overlap", "refuse"),
        ("organiser.conveyor", "off"),
        ("organiser.autonomy", "careful"),
        ("organiser.push_after_merge", "no"),
        ("organiser.archive_after_merge", "yes"),
    ];
    let with = |own: &[(&str, &str)]| {
        let mut m = map(&off);
        m.extend(map(own));
        m
    };
    assert_eq!(
        chosen("prototype"),
        with(&[
            ("roles.enabled", "developer, tester"),
            ("workflow.needs_you", "failures"),
            ("workflow.approve_plans", "no"),
            ("organiser.max_children", "4"),
        ])
    );
    assert_eq!(
        chosen("careful"),
        with(&[
            (
                "roles.enabled",
                "product, architect, developer, tester, reviewer, analyst, writer"
            ),
            ("workflow.needs_you", "every-merge"),
            ("workflow.approve_plans", "yes"),
            ("organiser.max_children", "2"),
        ])
    );
    assert_eq!(
        chosen("ui-heavy"),
        with(&[
            (
                "roles.enabled",
                "product, architect, designer, developer, tester, reviewer, analyst"
            ),
            ("roles.designer", "senior"),
            ("workflow.needs_you", "manual-checks"),
            ("workflow.approve_plans", "yes"),
            ("workflow.design_review", "ui-tasks"),
            ("organiser.max_children", "3"),
        ])
    );
    assert_eq!(
        chosen("autonomous"),
        map(&[
            ("roles.enabled", ROLES),
            ("workflow.needs_you", "failures"),
            ("workflow.approve_plans", "no"),
            ("organiser.max_children", "4"),
            ("organiser.archive_after_merge", "yes"),
            ("organiser.overlap", "rebase"),
            ("organiser.conveyor", "on"),
            ("organiser.autonomy", "hands-off"),
            ("organiser.push_after_merge", "yes"),
        ])
    );
    assert_eq!(preset("autonomous").title, "Autonomous");
    assert_eq!(settings::presets()[3].name, "autonomous");
}

#[test]
fn leaving_autonomous_turns_it_off_and_keeps_the_projects_own_lines() {
    let autonomous = settings::set_values(MINE, &chosen("autonomous")).unwrap();
    assert_eq!(
        settings::values(&autonomous)["organiser.conveyor"],
        "on",
        "{autonomous}"
    );
    for name in OTHERS {
        let out = settings::set_values(&autonomous, &chosen(name)).unwrap();
        let got = settings::values(&out);
        assert_eq!(got["organiser.conveyor"], "off", "{name}");
        assert_eq!(got["organiser.autonomy"], "careful", "{name}");
        assert_eq!(got["organiser.push_after_merge"], "no", "{name}");
        assert_eq!(got["organiser.overlap"], "refuse", "{name}");
        for (k, v) in settings::values(MINE) {
            if k.starts_with("project.") || k.starts_with("checks.") {
                assert_eq!(got[&k], v, "{name}: {k}");
            }
        }
    }
}

// ---------- the screen ----------

/// Loads the dashboard with a stand-in DOM, fills the form from presets and reports what the
/// screen then says. Arguments: dashboard.js, demo.js, the input file.
const HARNESS: &str = r##"
"use strict";
const fs = require("fs"), vm = require("vm");
const [dashboard, demo, inputFile] = process.argv.slice(2);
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
const calls = [];
const context = {
  // demo.js logs; stdout is the report.
  console: { error: console.error, warn: console.error, info: console.error, log: console.error },
  Node, URLSearchParams, URL, Headers, Response,
  document: {
    getElementById: (id) => walk(fixed.main, (n) => n.attrs.id === id) || fixed[id] || null,
    createElement: (tag) => new Node(tag),
    querySelector: () => null, querySelectorAll: () => [], addEventListener() {},
    body: new Node("body"), head: new Node("head"), activeElement: null, title: "",
  },
  location: { hash: "", search: "", origin: "http://x", href: "http://x/" },
  localStorage: { getItem: () => null, setItem() {} },
  setTimeout: () => 0, clearTimeout() {}, setInterval: () => 0, clearInterval() {},
  fetch: (url, init) => { calls.push(`${(init && init.method) || "GET"} ${url}`); return new Promise(() => {}); },
  addEventListener() {},
};
context.window = context;
vm.createContext(context);
// As index.html does: timeline.js first, which dashboard.js uses.
vm.runInContext(fs.readFileSync(dashboard.replace(/dashboard\.js$/, "timeline.js"), "utf8"), context, { filename: "timeline.js" });
vm.runInContext(fs.readFileSync(dashboard, "utf8"), context, { filename: "dashboard.js" });
const run = (code) => vm.runInContext(code, context);

context.input = input;
function open() {
  run(`{
    S.route = { view: "settings" }; S.mode = "settings"; S.name = "kiln";
    const orig = formFrom(parseToml(input.mine));
    S.settings = { name: "kiln", loading: false, error: null, toml: input.mine, etag: "1", orig,
      form: { ...orig }, presets: input.presets, presetErr: null, preset: input.presets[0].name,
      saving: false, msg: null, conflict: false };
    renderSettings();
  }`);
}
const apply = (name) => run(`S.settings.preset = ${JSON.stringify(name)}; applyPreset();`);
const byId = (id) => context.document.getElementById(id);
const text = (id) => (byId(id) ? byId(id).textContent : "");
function seen() {
  const save = walk(byId("savebar"), (n) => n.tag === "button" && n.textContent === "Save");
  return {
    form: run("({ ...S.settings.form })"),
    changed: run("changedKeys(S.settings)"),
    message: run("S.settings.msg ? S.settings.msg.text : ''"),
    unasked: text("unasked"),
    inForm: text("nocheck"),
    savebar: text("savebar"),
    canSave: !save.attrs.disabled,
  };
}
const type = (value) => {
  const box = walk(fixed.main, (n) => n.attrs["data-fk"] === "set:checks.on_stop");
  box.on.input({ target: Object.assign(box, { value }) });
};

const out = { presets: {}, leaving: {} };
open();
out.before = seen();
for (const p of input.presets) { open(); apply(p.name); out.presets[p.name] = seen(); }
for (const p of input.presets.slice(0, 3)) { open(); apply("autonomous"); apply(p.name); out.leaving[p.name] = seen(); }
open(); apply("autonomous");
type("cargo test"); out.typed = seen();
type("   "); out.blank = seen();
open(); run(`setForm("workflow.needs_you", "manual-checks", true)`); out.byHand = seen();
// Picked but not filled, then filled, then discarded.
const pick = (value) => walk(fixed.main, (n) => n.attrs["data-fk"] === "set:preset").on.change({ target: { value } });
open(); run(`S.settings.preset = ""; renderSettings()`);
out.picking = [text("notfilled")];
pick("careful"); out.picking.push(text("notfilled"), run("changedKeys(S.settings).length"));
apply("careful"); out.picking.push(text("notfilled"));
walk(byId("savebar"), (n) => n.tag === "button" && n.textContent === "Discard").on.click();
out.picking.push(text("notfilled"));
// The file says Autonomous: what filling another preset would save.
const auto = input.presets.find((p) => p.name === "autonomous").toml;
const saved = (toml) => run(`S.settings.orig = formFrom(parseToml(${JSON.stringify(toml)}));`);
out.fromSaved = {};
for (const p of input.presets.slice(0, 3)) {
  open(); saved(auto); run("S.settings.form = { ...S.settings.orig }"); apply(p.name); out.fromSaved[p.name] = seen();
}
// Conveyor was off when the page loaded; the file has since become Autonomous (a 409).
open(); apply("careful"); context.kept = run("editsToKeep(S.settings)");
out.kept = context.kept;
out.writes = calls.filter((c) => !c.startsWith("GET "));

// demo.js replaces window.fetch with one that answers the presets itself.
vm.runInContext(fs.readFileSync(demo, "utf8"), context, { filename: "demo.js" });
context.fetch("/api/presets").then((r) => r.json()).then((d) => {
  out.demo = d;
  process.stdout.write(JSON.stringify(out));
});
"##;

/// `None` (said on stderr) without node.
fn screen() -> Option<Value> {
    if Command::new("node").arg("--version").output().is_err() {
        eprintln!("skipped: node isn't on PATH, so dashboard.js can't be run here");
        return None;
    }
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "hived-presets-{}-{}",
        std::process::id(),
        N.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let harness = dir.join("harness.js");
    std::fs::write(&harness, HARNESS).unwrap();
    let input = dir.join("input.json");
    std::fs::write(
        &input,
        json!({"mine": MINE, "presets": settings::presets()}).to_string(),
    )
    .unwrap();
    let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets");
    let run = Command::new("node")
        .arg(&harness)
        .arg(assets.join("dashboard.js"))
        .arg(assets.join("demo.js"))
        .arg(&input)
        .output()
        .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    Some(serde_json::from_slice(&run.stdout).unwrap())
}

fn says<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap()
}

#[test]
fn the_screen_fills_the_form_warns_and_says_what_it_turned_off() {
    let Some(got) = screen() else { return };
    let mine = settings::values(MINE);
    assert_eq!(got["before"]["unasked"], "");
    assert_eq!(got["before"]["inForm"], "");

    for p in settings::presets() {
        let s = &got["presets"][&p.name];
        for (k, v) in chosen(&p.name) {
            assert_eq!(s["form"][&k], v, "{}: {k}", p.name);
        }
        // Name, checks and file lists: not one of them is touched.
        for (k, v) in &mine {
            if (k.starts_with("project.") || k.starts_with("checks."))
                && let Some(now) = s["form"].get(k)
            {
                assert_eq!(now, v.as_str(), "{}: {k}", p.name);
            }
        }
        for k in s["changed"].as_array().unwrap() {
            let k = k.as_str().unwrap();
            assert!(
                !k.starts_with("project.") && !k.starts_with("checks."),
                "{k}"
            );
        }
        assert_eq!(s["canSave"], true, "{}", p.name);
    }

    let auto = &got["presets"]["autonomous"];
    let line = says(auto, "unasked");
    for part in [
        "every task starts, is merged, is pushed and is archived without asking you",
        "possible data loss, money, publishing, security",
        "checks only you can do",
    ] {
        assert!(line.contains(part), "{line}");
    }
    let warning = "nothing would catch a bad change before it is merged";
    assert!(says(auto, "inForm").contains(warning), "{auto}");
    assert!(says(auto, "savebar").contains(warning), "{auto}");
    assert!(!says(auto, "message").contains("Turned off"), "{auto}");
    // Careful asks for every merge, so there is nothing to warn about.
    assert_eq!(got["presets"]["careful"]["inForm"], "");
    assert_eq!(got["presets"]["careful"]["unasked"], "");
    assert!(!says(&got["presets"]["careful"], "message").contains("Turned off"));

    for name in OTHERS {
        let s = &got["leaving"][name];
        assert_eq!(s["form"]["organiser.conveyor"], "off", "{name}");
        assert_eq!(s["form"]["organiser.autonomy"], "careful", "{name}");
        assert_eq!(s["form"]["organiser.push_after_merge"], "no", "{name}");
        let m = says(s, "message");
        assert!(
            m.contains("Turned off in the form: Conveyor and Push after merge.")
                && m.contains("back to Careful"),
            "{name}: {m}"
        );
        assert_eq!(s["unasked"], "", "{name}");
    }

    // The warning follows the checks field as it is typed in; blanks are no check.
    for key in ["inForm", "savebar"] {
        assert!(!says(&got["typed"], key).contains(warning), "{key}");
        assert!(says(&got["blank"], key).contains(warning), "{key}");
        assert!(says(&got["byHand"], key).contains(warning), "{key}");
    }
    assert_eq!(got["blank"]["canSave"], true);

    // Picking says it isn't applied yet, and changes nothing; Discard goes back to that.
    let not_yet = "Not applied yet: press “Fill the form”, then Save.";
    assert_eq!(got["picking"], json!(["", not_yet, 0, "", not_yet]));

    // From a saved Autonomous, Save sends all three as off; and after a conflict they are kept,
    // though they weren't changes to the file as first read.
    for (k, v) in [
        ("organiser.conveyor", "off"),
        ("organiser.autonomy", "careful"),
        ("organiser.push_after_merge", "no"),
    ] {
        for name in OTHERS {
            let s = &got["fromSaved"][name];
            assert_eq!(s["form"][k], v, "{name}");
            assert!(
                s["changed"].as_array().unwrap().contains(&json!(k)),
                "{name}: {k}"
            );
        }
        assert_eq!(got["kept"]["form"][k], v);
        assert!(
            got["kept"]["keys"].as_array().unwrap().contains(&json!(k)),
            "{k}"
        );
    }

    // Filling the form sends nothing: only Save writes.
    assert_eq!(got["writes"], json!([]));
}

#[test]
fn the_demo_has_the_same_presets_as_the_files() {
    let Some(got) = screen() else { return };
    let demo = got["demo"].as_array().unwrap();
    let real = settings::presets();
    assert_eq!(demo.len(), real.len());
    for (d, r) in demo.iter().zip(&real) {
        assert_eq!(says(d, "name"), r.name);
        assert_eq!(says(d, "title"), r.title);
        assert_eq!(says(d, "summary").trim_end_matches('.'), r.summary);
        assert_eq!(
            settings::values(says(d, "toml")),
            settings::values(&r.toml),
            "{}",
            r.name
        );
    }
}
