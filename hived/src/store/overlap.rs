//! Whether two tasks' `files` globs could name the same file (docs/board-format.md#rules).
//!
//! `globset` matches paths, not globs against globs, so patterns are compared segment by
//! segment: `**` spans any number of segments, a literal segment is matched with `globset`,
//! and two wildcard segments are compared by their literal prefix and suffix. When unsure it
//! answers "overlap": a false overlap only delays a task, a missed one lets two agents edit
//! the same file.

use globset::{GlobBuilder, GlobMatcher};
use std::cell::OnceCell;

/// Any pattern of `a` could match a path some pattern of `b` matches.
pub fn lists_overlap(a: &[String], b: &[String]) -> bool {
    a.iter().any(|x| b.iter().any(|y| patterns_overlap(x, y)))
}

/// Two glob patterns could match a common path. A pattern with no wildcard in its last
/// segment also covers what is under it, since it may name a directory. On Windows and macOS,
/// whose file systems ignore case, so does the comparison.
pub fn patterns_overlap(a: &str, b: &str) -> bool {
    Pattern::new(a).overlaps(&Pattern::new(b))
}

/// A `files` pattern taken apart once, to compare with many others ([`patterns_overlap`]).
#[derive(Debug)]
pub struct Pattern(Vec<Segment>);

#[derive(Debug)]
struct Segment {
    text: String,
    meta: bool,
    /// Compiled when first needed; `None` inside for a bad glob.
    glob: OnceCell<Option<GlobMatcher>>,
}

impl Pattern {
    pub fn new(p: &str) -> Pattern {
        Pattern(
            segments(p)
                .into_iter()
                .map(|text| Segment {
                    meta: has_meta(&text),
                    text,
                    glob: OnceCell::new(),
                })
                .collect(),
        )
    }

    pub fn overlaps(&self, other: &Pattern) -> bool {
        let (a, b) = (&self.0[..], &other.0[..]);
        let (Some(x), Some(y)) = (a.first(), b.first()) else {
            return false;
        };
        // Most pairs part at the first folder, which needs no table.
        if x.text != "**" && y.text != "**" && !x.overlaps(y) {
            return false;
        }
        seq(a, b, 0, 0, &mut vec![None; (a.len() + 1) * (b.len() + 1)])
    }
}

impl Segment {
    fn overlaps(&self, other: &Segment) -> bool {
        match (self.meta, other.meta) {
            (false, false) => self.text == other.text,
            (false, true) => other.matches(&self.text),
            (true, false) => self.matches(&other.text),
            (true, true) => {
                let (px, sx) = affixes(&self.text);
                let (py, sy) = affixes(&other.text);
                (px.starts_with(py) || py.starts_with(px)) && (sx.ends_with(sy) || sy.ends_with(sx))
            }
        }
    }

    /// A bad glob counts as matching (see the module note).
    fn matches(&self, name: &str) -> bool {
        self.glob
            .get_or_init(|| compile(&self.text))
            .as_ref()
            .is_none_or(|m| m.is_match(name))
    }
}

/// Whether every path `small` could name, `big` names too. When unsure, `false`.
pub fn covers(big: &str, small: &str) -> bool {
    // A literal last segment may name a folder, so `segments` lets it run on. Under a
    // pattern that stops at files (`a/{b,c}.rs`), take `a/c.rs` as the file it names. A last
    // segment with no dot (`a/sub`) may be a folder, so it keeps running on.
    let last = small.trim().rsplit(['/', '\\']).next().unwrap_or("");
    let file = !has_meta(last) && last.contains('.');
    let (big, mut small) = (segments(big), segments(small));
    if file && big.last().is_some_and(|s| s != "**") && small.last().is_some_and(|s| s == "**") {
        small.pop();
    }
    !big.is_empty() && !small.is_empty() && within(&big, &small, 0, 0, &mut memo(&big, &small))
}

const META: &[char] = &['*', '?', '[', '{'];
const META_END: &[char] = &['*', '?', ']', '}'];

fn has_meta(s: &str) -> bool {
    s.contains(META)
}

/// Whether the file system this runs on finds `a` and `A` at the same place.
const IGNORES_CASE: bool = cfg!(any(windows, target_os = "macos"));

fn segments(p: &str) -> Vec<String> {
    let mut p = p.trim().to_string();
    if IGNORES_CASE {
        p = p.to_lowercase();
    }
    // There `\` separates folders, as it does for globset.
    if cfg!(windows) {
        p = p.replace('\\', "/");
    }
    let p = p.strip_prefix("./").unwrap_or(&p);
    let mut segs: Vec<String> = p
        .split('/')
        .filter(|s| !s.is_empty() && *s != ".")
        .map(|s| {
            if s != "**" && s.contains("**") {
                s.replace("**", "*")
            } else {
                s.to_string()
            }
        })
        .collect();
    // `**/**` names what `**` does.
    segs.dedup_by(|a, b| a == "**" && b == "**");
    if segs.last().is_some_and(|s| !has_meta(s)) {
        segs.push("**".into());
    }
    segs
}

/// An unanswered table over the positions of `a` and `b`.
fn memo(a: &[String], b: &[String]) -> Vec<Option<bool>> {
    vec![None; (a.len() + 1) * (b.len() + 1)]
}

/// Whether `a[i..]` and `b[j..]` could name a common path. Each pair of positions is worked out
/// once: without that, many `**` take exponential time.
fn seq(a: &[Segment], b: &[Segment], i: usize, j: usize, seen: &mut [Option<bool>]) -> bool {
    let key = i * (b.len() + 1) + j;
    if let Some(answer) = seen[key] {
        return answer;
    }
    let any_depth = |s: &Segment| s.text == "**";
    let answer = match (a.get(i), b.get(j)) {
        (None, None) => true,
        (Some(x), _) if any_depth(x) => {
            seq(a, b, i + 1, j, seen) || (j < b.len() && seq(a, b, i, j + 1, seen))
        }
        (_, Some(y)) if any_depth(y) => {
            seq(a, b, i, j + 1, seen) || (i < a.len() && seq(a, b, i + 1, j, seen))
        }
        (None, _) | (_, None) => false,
        (Some(x), Some(y)) => x.overlaps(y) && seq(a, b, i + 1, j + 1, seen),
    };
    seen[key] = Some(answer);
    answer
}

/// [`covers`] from `big[i..]` and `small[j..]`.
fn within(big: &[String], small: &[String], i: usize, j: usize, seen: &mut [Option<bool>]) -> bool {
    let key = i * (small.len() + 1) + j;
    if let Some(answer) = seen[key] {
        return answer;
    }
    let answer = match (
        big.get(i).map(String::as_str),
        small.get(j).map(String::as_str),
    ) {
        (None, None) => true,
        (Some("**"), _) => {
            within(big, small, i + 1, j, seen)
                || (j < small.len() && within(big, small, i, j + 1, seen))
        }
        (None, _) | (_, None | Some("**")) => false,
        (Some(x), Some(y)) => segment_covers(x, y) && within(big, small, i + 1, j + 1, seen),
    };
    seen[key] = Some(answer);
    answer
}

/// Every name segment `y` matches, `x` matches too. Only the plain cases: the same text, `*`,
/// a literal `y`, and one-star `x` around `y`'s literal ends.
fn segment_covers(x: &str, y: &str) -> bool {
    if x == y || x == "*" {
        return true;
    }
    if !has_meta(y) {
        return has_meta(x) && glob_matches(x, y);
    }
    match x.split_once('*') {
        Some((before, after)) if !has_meta(before) && !has_meta(after) => {
            let (start, end) = affixes(y);
            start.starts_with(before) && end.ends_with(after)
        }
        _ => false,
    }
}

/// A bad glob counts as matching (see the module note).
fn glob_matches(glob: &str, segment: &str) -> bool {
    compile(glob).is_none_or(|m| m.is_match(segment))
}

/// `None` for a bad glob. An empty choice counts, as in a shell: `a{,b}` names `a`.
pub(super) fn compile(glob: &str) -> Option<GlobMatcher> {
    GlobBuilder::new(glob)
        .empty_alternates(true)
        .build()
        .ok()
        .map(|g| g.compile_matcher())
}

/// The literal text before the first wildcard and after the last one.
fn affixes(s: &str) -> (&str, &str) {
    let start = s.find(META).unwrap_or(s.len());
    let end = s.rfind(META_END).map_or(s.len(), |i| i + 1);
    (&s[..start], &s[end.max(start)..])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlaps() {
        let yes = [
            ("crates/a/**", "crates/a/src/lib.rs"),
            ("crates/a/**", "crates/**"),
            ("**", "anything/at/all"),
            ("src/*.rs", "src/main.rs"),
            ("src/store_*.rs", "src/*_impl.rs"),
            ("crates/a", "crates/a/src/lib.rs"),
            ("./src/x.rs", "src/x.rs"),
            ("src/**/mod.rs", "src/store/mod.rs"),
            ("hived/src/**", "hived/src/store/**"),
            ("assets/{a,b}.png", "assets/a.png"),
        ];
        for (a, b) in yes {
            assert!(patterns_overlap(a, b), "{a} vs {b}");
            assert!(patterns_overlap(b, a), "{b} vs {a}");
        }
    }

    #[test]
    fn disjoint() {
        let no = [
            ("crates/a/**", "crates/b/**"),
            ("src/*.rs", "src/sub/x.rs"),
            ("src/*.rs", "src/x.toml"),
            ("hived/src/store/**", "hived/src/mcp/**"),
            ("hived/tests/store_*.rs", "hived/tests/http_*.rs"),
            ("src/main.rs", "src/lib.rs"),
            ("docs/a.md", "docs/a.md.bak"),
        ];
        for (a, b) in no {
            assert!(!patterns_overlap(a, b), "{a} vs {b}");
            assert!(!patterns_overlap(b, a), "{b} vs {a}");
        }
    }

    #[test]
    fn covering() {
        let yes = [
            ("core/**", "core/api.rs"),
            ("core", "core/x/y.rs"),
            ("core/**", "core/*.rs"),
            ("**", "a/**/b"),
            ("src/*.rs", "src/store_*.rs"),
            ("a/{b,c}.rs", "a/c.rs"),
        ];
        for (big, small) in yes {
            assert!(covers(big, small), "{big} covers {small}");
        }
        let no = [
            ("core/api.rs", "core/**"),
            ("core/*", "core/**"),
            ("core/*", "core/sub"),
            ("core/a.rs", "core/b.rs"),
            ("src/*.rs", "src/*"),
            ("src/*_impl.rs", "src/store_*.rs"),
            ("**/x.rs", "a/**"),
        ];
        for (big, small) in no {
            assert!(!covers(big, small), "{big} does not cover {small}");
        }
    }

    #[test]
    fn case_follows_the_file_system() {
        assert_eq!(patterns_overlap("Cargo.lock", "cargo.lock"), IGNORES_CASE);
        assert_eq!(patterns_overlap("core/*.RS", "Core/api.rs"), IGNORES_CASE);
        assert_eq!(covers("core/**", "CORE/x.rs"), IGNORES_CASE);
    }

    #[test]
    fn lists() {
        let a = vec!["x/**".to_string(), "y.rs".to_string()];
        assert!(lists_overlap(&a, &["y.rs".to_string()]));
        assert!(!lists_overlap(&a, &["z/**".to_string()]));
        assert!(!lists_overlap(&a, &[]));
    }
}
