//! Project settings: reading and editing `hive.toml` (docs/config.md, docs/settings.md), and the
//! presets in `templates/presets/`. Routes: `GET`/`PUT /api/projects/{p}/settings`,
//! `GET /api/presets` (docs/v2-plan.md#new-routes).
//!
//! `hive.toml` is edited line by line, never re-serialized: comments, blank lines, order and
//! keys hive doesn't know all stay as they were. Each value sits on its own line as
//! `key = "value"` (numbers bare), the shape the gate scripts' line parser reads.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// `GET /api/projects/{p}/settings` (and the answer to a `PUT`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    /// The whole file; empty when there is none yet.
    pub toml: String,
    /// Every `key = value` line by `section.key` (`"checks.on_stop"`), values unquoted.
    pub values: BTreeMap<String, String>,
    /// Changes whenever the file does; a `PUT` must send the one it read.
    pub etag: String,
}

impl Settings {
    pub fn from_text(toml: String) -> Self {
        Settings {
            values: values(&toml),
            etag: etag(&toml),
            toml,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum SettingsError {
    #[error("{0}")]
    BadInput(String),
    #[error("hive.toml changed since it was read: read it again and redo the change")]
    Conflict,
    #[error("{0}")]
    Io(String),
}

/// The file the settings live in: `hive.toml` in the project's main checkout.
pub fn file(root: &Path) -> PathBuf {
    crate::mcp::project::main_checkout(root).join("hive.toml")
}

/// Reads `hive.toml`; a missing file reads as empty.
pub fn load(path: &Path) -> Result<Settings, SettingsError> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Settings::from_text(text)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            Ok(Settings::from_text(String::new()))
        }
        Err(e) => Err(SettingsError::Io(format!(
            "reading {}: {e}",
            path.display()
        ))),
    }
}

/// One `PUT` at a time per process, so read-check-write can't interleave here.
static SAVING: Mutex<()> = Mutex::new(());

/// Sets `values` in the file at `path` if it still has `etag`. Returns the new settings and
/// the keys whose value actually changed (the file is only written when some did).
pub fn save(
    path: &Path,
    new: &BTreeMap<String, String>,
    expected_etag: &str,
) -> Result<(Settings, Vec<String>), SettingsError> {
    let _one = SAVING.lock().unwrap_or_else(|e| e.into_inner());
    let current = load(path)?;
    if current.etag != expected_etag {
        return Err(SettingsError::Conflict);
    }
    let changed: Vec<String> = new
        .iter()
        .filter(|(k, v)| current.values.get(*k) != Some(*v))
        .map(|(k, _)| k.clone())
        .collect();
    let text = set_values(&current.toml, new)?;
    if changed.is_empty() {
        return Ok((current, changed));
    }
    write_atomically(path, &text)?;
    Ok((Settings::from_text(text), changed))
}

fn write_atomically(path: &Path, text: &str) -> Result<(), SettingsError> {
    let io = |e: std::io::Error| SettingsError::Io(format!("writing {}: {e}", path.display()));
    let tmp = path.with_file_name(format!(".hive.toml.{}.tmp", std::process::id()));
    std::fs::write(&tmp, text).map_err(io)?;
    // Keep the file's permissions.
    if let Ok(meta) = std::fs::metadata(path) {
        let _ = std::fs::set_permissions(&tmp, meta.permissions());
    }
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        io(e)
    })
}

/// An etag for the file text: FNV-1a 64, hex.
pub fn etag(text: &str) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in text.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{h:016x}")
}

/// One `key = value` line, split up.
struct Assignment<'a> {
    key: &'a str,
    /// Byte range of the value as written (quotes included).
    value: std::ops::Range<usize>,
    decoded: String,
    quoted: bool,
}

/// `[section]` (a trailing comment allowed) → the section name.
fn section_header(line: &str) -> Option<&str> {
    let t = line.trim();
    let rest = t.strip_prefix('[')?;
    if rest.starts_with('[') {
        return None; // [[array of tables]]: not used by hive
    }
    let (name, after) = rest.split_once(']')?;
    let after = after.trim();
    (after.is_empty() || after.starts_with('#')).then_some(name.trim())
}

fn parse_assignment(line: &str) -> Option<Assignment<'_>> {
    let t = line.trim_start();
    if t.starts_with('#') || t.starts_with('[') {
        return None;
    }
    let eq = line.find('=')?;
    let key = line[..eq].trim();
    if key.is_empty() || !key.chars().all(key_char) {
        return None;
    }
    let after = &line[eq + 1..];
    let start = eq + 1 + (after.len() - after.trim_start().len());
    let rest = &line[start..];
    if let Some(body) = rest.strip_prefix('"') {
        let mut decoded = String::new();
        let mut chars = body.char_indices();
        while let Some((i, c)) = chars.next() {
            match c {
                '"' => {
                    return Some(Assignment {
                        key,
                        value: start..start + 1 + i + 1,
                        decoded,
                        quoted: true,
                    });
                }
                '\\' => match chars.next()?.1 {
                    'n' => decoded.push('\n'),
                    't' => decoded.push('\t'),
                    'r' => decoded.push('\r'),
                    other => decoded.push(other),
                },
                c => decoded.push(c),
            }
        }
        None
    } else if let Some(body) = rest.strip_prefix('\'') {
        let end = body.find('\'')?;
        Some(Assignment {
            key,
            value: start..start + end + 2,
            decoded: body[..end].to_string(),
            quoted: true,
        })
    } else {
        let raw = rest.split('#').next().unwrap_or("").trim_end();
        Some(Assignment {
            key,
            value: start..start + raw.len(),
            decoded: raw.to_string(),
            quoted: false,
        })
    }
}

fn key_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '-'
}

/// A leading UTF-8 byte order mark (some Windows editors write one): not part of the first line.
const BOM: char = '\u{feff}';

/// Every value in the file by `section.key` (keys before any section: just `key`).
pub fn values(toml: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let mut section: Option<&str> = None;
    for line in toml.strip_prefix(BOM).unwrap_or(toml).lines() {
        if let Some(s) = section_header(line) {
            section = Some(s);
        } else if let Some(a) = parse_assignment(line) {
            let key = match section {
                Some(s) => format!("{s}.{}", a.key),
                None => a.key.to_string(),
            };
            out.entry(key).or_insert(a.decoded);
        }
    }
    out
}

/// `section.key` → (section, key), both made of letters, digits, `_` and `-`.
fn split_key(full: &str) -> Result<(&str, &str), SettingsError> {
    let bad = || {
        SettingsError::BadInput(format!(
            "`{full}` is not a setting key: use `section.key`, like `checks.on_stop`"
        ))
    };
    let (s, k) = full.split_once('.').ok_or_else(bad)?;
    let ok = |p: &str| !p.is_empty() && p.chars().all(key_char);
    if ok(s) && ok(k) {
        Ok((s, k))
    } else {
        Err(bad())
    }
}

fn is_number(v: &str) -> bool {
    let digits = v.strip_prefix('-').unwrap_or(v);
    !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit())
}

fn quote(v: &str) -> String {
    format!("\"{}\"", v.replace('\\', "\\\\").replace('"', "\\\""))
}

/// How a value is written: numbers bare unless the line had it quoted, the rest quoted.
fn encode(v: &str, was_quoted: Option<bool>) -> String {
    if is_number(v) && was_quoted != Some(true) {
        v.to_string()
    } else {
        quote(v)
    }
}

/// The file with each `section.key` set to its value. An existing line keeps its key spacing
/// and any trailing comment; a new key goes after its section's last key (or right under its
/// header); a new section goes at the end.
pub fn set_values(toml: &str, new: &BTreeMap<String, String>) -> Result<String, SettingsError> {
    let body = toml.strip_prefix(BOM).unwrap_or(toml);
    let mut lines: Vec<String> = body.lines().map(String::from).collect();
    for (full, value) in new {
        let (section, key) = split_key(full)?;
        if value.contains(['\n', '\r']) {
            return Err(SettingsError::BadInput(format!(
                "`{full}` must be one line (docs/config.md)"
            )));
        }
        set_one(&mut lines, section, key, value);
    }
    let mut out = lines.join("\n");
    // Kept if the file had one.
    if body.len() < toml.len() {
        out.insert(0, BOM);
    }
    if body.ends_with('\n') || body.is_empty() {
        out.push('\n');
    }
    Ok(out)
}

fn set_one(lines: &mut Vec<String>, section: &str, key: &str, value: &str) {
    let mut current: Option<String> = None;
    let mut header: Option<usize> = None;
    let mut last_key: Option<usize> = None;
    for (i, line) in lines.iter().enumerate() {
        if let Some(s) = section_header(line) {
            if header.is_some() {
                break; // past our section
            }
            current = Some(s.to_string());
            if s == section {
                header = Some(i);
            }
            continue;
        }
        if current.as_deref() != Some(section) {
            continue;
        }
        if let Some(a) = parse_assignment(line) {
            if a.key == key {
                let encoded = encode(value, Some(a.quoted));
                let mut l = line.clone();
                l.replace_range(a.value.clone(), &encoded);
                lines[i] = l;
                return;
            }
            last_key = Some(i);
        }
    }
    let new_line = format!("{key} = {}", encode(value, None));
    match (header, last_key) {
        (_, Some(i)) | (Some(i), None) => lines.insert(i + 1, new_line),
        (None, None) => {
            while lines.last().is_some_and(|l| l.trim().is_empty()) {
                lines.pop();
            }
            if !lines.is_empty() {
                lines.push(String::new());
            }
            lines.push(format!("[{section}]"));
            lines.push(new_line);
        }
    }
}

/// `GET /api/presets` item: a starter `hive.toml`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Preset {
    /// File name without `.toml`: `prototype`.
    pub name: String,
    pub title: String,
    pub summary: String,
    pub toml: String,
}

/// The preset files, built in: (name, text). Same order as docs/settings.md.
const PRESETS: [(&str, &str); 4] = [
    (
        "prototype",
        include_str!("../../templates/presets/prototype.toml"),
    ),
    (
        "careful",
        include_str!("../../templates/presets/careful.toml"),
    ),
    (
        "ui-heavy",
        include_str!("../../templates/presets/ui-heavy.toml"),
    ),
    // Last: the settings screen preselects the first, which must not be the unattended one.
    (
        "autonomous",
        include_str!("../../templates/presets/autonomous.toml"),
    ),
];

/// One-line summaries, from docs/settings.md#presets. A preset file can carry its own as a
/// `# summary: ...` comment line, which wins.
fn known_summary(name: &str) -> &'static str {
    match name {
        "prototype" => {
            "Trying an idea fast: Developer and Tester only; you're involved for failures only; up to 4 in parallel"
        }
        "careful" => {
            "Shared or long-lived code: every role except Designer; you approve plans and every merge; 2 in parallel"
        }
        "ui-heavy" => {
            "Apps like kiln: Designer on, design review on UI tasks, manual checks on; 3 in parallel"
        }
        "autonomous" => {
            "Running unattended: every role; every task starts, merges, is pushed and archived without asking, apart from what always asks; up to 4 in parallel"
        }
        _ => "",
    }
}

pub fn presets() -> Vec<Preset> {
    PRESETS
        .iter()
        .map(|(name, text)| preset(name, text))
        .collect()
}

fn preset(name: &str, text: &str) -> Preset {
    let comment = |prefix: &str| {
        text.lines()
            .filter_map(|l| l.trim().strip_prefix('#'))
            .find_map(|l| l.trim().strip_prefix(prefix).map(|r| r.trim().to_string()))
    };
    // "# hive preset: Careful. Settings: docs/settings.md" → "Careful"
    let title = comment("hive preset:")
        .map(|t| t.split('.').next().unwrap_or("").trim().to_string())
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| name.to_string());
    let summary = comment("summary:").unwrap_or_else(|| known_summary(name).to_string());
    Preset {
        name: name.to_string(),
        title,
        summary,
        toml: text.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn reads_values_by_section() {
        let v = values(
            "# top\n[project]\nname = \"kiln\" # the name\n\n[checks]\nmax_stop_retries = 3\non_stop = 'cargo test'\n",
        );
        assert_eq!(v["project.name"], "kiln");
        assert_eq!(v["checks.max_stop_retries"], "3");
        assert_eq!(v["checks.on_stop"], "cargo test");
    }

    #[test]
    fn quoted_values_unescape() {
        let v = values("[c]\na = \"say \\\"hi\\\" # not a comment\"\n");
        assert_eq!(v["c.a"], "say \"hi\" # not a comment");
    }

    #[test]
    fn presets_are_built_in() {
        let ps = presets();
        assert_eq!(
            ps.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(),
            ["prototype", "careful", "ui-heavy", "autonomous"]
        );
        assert_eq!(ps[1].title, "Careful");
        assert!(ps.iter().all(|p| !p.summary.is_empty()));
        assert_eq!(values(&ps[0].toml)["organiser.max_children"], "4");
    }

    #[test]
    fn sets_new_keys_and_sections() {
        let text = "[checks]\non_stop = \"x\"\n\n[other]\nk = 1\n";
        let out = set_values(
            text,
            &map(&[
                ("checks.on_edit", "fmt"),
                ("workflow.needs_you", "failures"),
                ("organiser.max_children", "3"),
            ]),
        )
        .unwrap();
        assert_eq!(
            out,
            "[checks]\non_stop = \"x\"\non_edit = \"fmt\"\n\n[other]\nk = 1\n\n[organiser]\nmax_children = 3\n\n[workflow]\nneeds_you = \"failures\"\n"
        );
    }

    #[test]
    fn a_byte_order_mark_is_read_past_and_kept() {
        let text = "\u{feff}[organiser]\nmax_children = 2\n";
        assert_eq!(values(text)["organiser.max_children"], "2");
        let out = set_values(text, &map(&[("organiser.overlap", "rebase")])).unwrap();
        assert_eq!(
            out,
            "\u{feff}[organiser]\nmax_children = 2\noverlap = \"rebase\"\n"
        );
        assert_eq!(out.matches("[organiser]").count(), 1);
    }

    #[test]
    fn rejects_bad_keys_and_multiline_values() {
        assert!(set_values("", &map(&[("nosection", "x")])).is_err());
        assert!(set_values("", &map(&[("a.b c", "x")])).is_err());
        assert!(set_values("", &map(&[("a.b", "x\ny")])).is_err());
    }
}
