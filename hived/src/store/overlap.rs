//! Whether two tasks' `files` globs could name the same file (docs/board-format.md#rules).
//!
//! `globset` matches paths, not globs against globs, so patterns are compared segment by
//! segment: `**` spans any number of segments, a literal segment is matched with `globset`,
//! and two wildcard segments are compared by their literal prefix and suffix. When unsure it
//! answers "overlap": a false overlap only delays a task, a missed one lets two agents edit
//! the same file.

use globset::Glob;

/// Any pattern of `a` could match a path some pattern of `b` matches.
pub fn lists_overlap(a: &[String], b: &[String]) -> bool {
    a.iter().any(|x| b.iter().any(|y| patterns_overlap(x, y)))
}

/// Two glob patterns could match a common path. A pattern with no wildcard in its last
/// segment also covers what is under it, since it may name a directory.
pub fn patterns_overlap(a: &str, b: &str) -> bool {
    let (a, b) = (segments(a), segments(b));
    if a.is_empty() || b.is_empty() {
        return false;
    }
    seq(&a, &b)
}

const META: &[char] = &['*', '?', '[', '{'];
const META_END: &[char] = &['*', '?', ']', '}'];

fn has_meta(s: &str) -> bool {
    s.contains(META)
}

fn segments(p: &str) -> Vec<String> {
    let p = p.trim();
    let p = p.strip_prefix("./").unwrap_or(p);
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
    if segs.last().is_some_and(|s| !has_meta(s)) {
        segs.push("**".into());
    }
    segs
}

fn seq(a: &[String], b: &[String]) -> bool {
    match (a.first().map(String::as_str), b.first().map(String::as_str)) {
        (None, None) => true,
        (Some("**"), _) => seq(&a[1..], b) || (!b.is_empty() && seq(a, &b[1..])),
        (_, Some("**")) => seq(a, &b[1..]) || (!a.is_empty() && seq(&a[1..], b)),
        (None, _) | (_, None) => false,
        (Some(x), Some(y)) => segment_overlap(x, y) && seq(&a[1..], &b[1..]),
    }
}

fn segment_overlap(x: &str, y: &str) -> bool {
    match (has_meta(x), has_meta(y)) {
        (false, false) => x == y,
        (false, true) => glob_matches(y, x),
        (true, false) => glob_matches(x, y),
        (true, true) => {
            let (px, sx) = affixes(x);
            let (py, sy) = affixes(y);
            (px.starts_with(py) || py.starts_with(px)) && (sx.ends_with(sy) || sy.ends_with(sx))
        }
    }
}

/// A bad glob counts as matching (see the module note).
fn glob_matches(glob: &str, segment: &str) -> bool {
    Glob::new(glob)
        .map(|g| g.compile_matcher().is_match(segment))
        .unwrap_or(true)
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
    fn lists() {
        let a = vec!["x/**".to_string(), "y.rs".to_string()];
        assert!(lists_overlap(&a, &["y.rs".to_string()]));
        assert!(!lists_overlap(&a, &["z/**".to_string()]));
        assert!(!lists_overlap(&a, &[]));
    }
}
