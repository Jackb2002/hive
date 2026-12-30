//! Removes passwords, keys and tokens from text before hived keeps it
//! (docs/components/handover.md#task-records). Hand-written, linear in the text's length.
//! It errs towards removing: a record with a gap is better than one with a secret. So it does
//! not work out where a secret ends: after a name that says "secret", the rest of the line goes.
//!
//! Each detector marks byte ranges to remove; they are merged and replaced by [`REMOVED`].

/// What stands where something was removed.
pub const REMOVED: &str = "[removed]";

/// The most lines a value that goes on is followed for: under an open quote or bracket, and in
/// an indented block.
const OPEN_LINES: usize = 20;
const BLOCK_LINES: usize = 200;
/// Longer than this and a value is never plainly harmless.
const HARMLESS_MAX: usize = 256;

/// `text` without colour codes and control characters and with what looks like a secret
/// replaced, and how many places were replaced. Redacting the answer again changes nothing.
pub fn redact(text: &str) -> (String, usize) {
    let mut out = clean(text);
    let mut count = 0;
    // A second look finds what the first one uncovered; it settles at once on almost all text.
    for _ in 0..4 {
        let spans = find(&out);
        let (next, n) = apply(&out, spans);
        if n == 0 {
            break;
        }
        count += n;
        out = next;
    }
    (out, count)
}

/// Drops terminal escape sequences, control characters but `\n` and `\t`, and invisible
/// characters: any of them could split a secret so that no detector sees it.
fn clean(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\u{1b}' => match chars.peek() {
                Some('[') => {
                    chars.next();
                    while chars
                        .next_if(|c| ('\u{20}'..='\u{3f}').contains(c))
                        .is_some()
                    {}
                    chars.next_if(|c| ('\u{40}'..='\u{7e}').contains(c));
                }
                Some(']') => {
                    chars.next();
                    while chars
                        .next_if(|&c| c != '\u{7}' && c != '\u{1b}' && c != '\n')
                        .is_some()
                    {}
                    chars.next_if_eq(&'\u{7}');
                }
                _ => {}
            },
            '\n' | '\t' => out.push(c),
            // Format characters that show as nothing: soft hyphen, zero width, direction
            // marks, invisible operators, variation selectors, the BOM and the tag characters.
            '\u{ad}'
            | '\u{34f}'
            | '\u{61c}'
            | '\u{180b}'..='\u{180f}'
            | '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}'
            | '\u{fe00}'..='\u{fe0f}'
            | '\u{feff}'
            | '\u{fff9}'..='\u{fffb}'
            | '\u{e0000}'..='\u{e01ef}' => {}
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

type Spans = Vec<(usize, usize)>;

fn find(s: &str) -> Spans {
    let low = s.to_ascii_lowercase();
    let mut spans = Spans::new();
    private_keys(s, &mut spans);
    base64_lines(s, &mut spans);
    schemes(s, &low, &mut spans);
    named_values(s, &mut spans);
    name_value_pairs(s, &low, &mut spans);
    addresses(s, &mut spans);
    urls(s, &mut spans);
    query_values(s, &mut spans);
    known_tokens(s, &mut spans);
    random_runs(s, &mut spans);
    command_lines(s, &mut spans);
    spans
}

/// Replaces the marked ranges, overlapping ones as one. Ranges already removed don't count.
fn apply(s: &str, mut spans: Spans) -> (String, usize) {
    spans.sort_unstable();
    let mut merged: Spans = Vec::new();
    for (mut a, mut b) in spans {
        b = b.min(s.len());
        while a > 0 && !s.is_char_boundary(a) {
            a -= 1;
        }
        while b < s.len() && !s.is_char_boundary(b) {
            b += 1;
        }
        if a >= b {
            continue;
        }
        match merged.last_mut() {
            Some(last) if a < last.1 => last.1 = last.1.max(b),
            _ => merged.push((a, b)),
        }
    }
    let mut out = String::with_capacity(s.len());
    let (mut at, mut n) = (0, 0);
    for (a, b) in merged {
        if s[a..b].replace(REMOVED, "").is_empty() {
            continue;
        }
        out.push_str(&s[at..a]);
        out.push_str(REMOVED);
        at = b;
        n += 1;
    }
    out.push_str(&s[at..]);
    (out, n)
}

/// Where the line holding a position ends. Positions must not go back past an earlier line.
struct Eol<'a> {
    b: &'a [u8],
    from: usize,
    end: usize,
}

impl<'a> Eol<'a> {
    fn new(s: &'a str) -> Self {
        Eol {
            b: s.as_bytes(),
            from: 1,
            end: 0,
        }
    }

    fn at(&mut self, pos: usize) -> usize {
        if pos < self.from || pos > self.end {
            self.from = pos;
            self.end = self.b[pos.min(self.b.len())..]
                .iter()
                .position(|&c| c == b'\n')
                .map_or(self.b.len(), |i| pos + i);
        }
        self.end
    }
}

fn skip_blanks(b: &[u8], mut i: usize) -> usize {
    while i < b.len() && (b[i] == b' ' || b[i] == b'\t') {
        i += 1;
    }
    i
}

/// The quote opening at `i`: its length and character. Backslashes before it count, as in JSON
/// written into a string, once or several times over.
fn quote_at(b: &[u8], i: usize) -> Option<(usize, u8)> {
    let mut n = 0;
    while n < 32 && b.get(i + n) == Some(&b'\\') {
        n += 1;
    }
    match b.get(i + n)? {
        c @ (b'"' | b'\'') => Some((n + 1, *c)),
        b'`' if n == 0 => Some((1, b'`')),
        _ => None,
    }
}

/// The inside of a quoted value opened at `i`: up to the matching quote, else to `eol` or the
/// line's end.
fn quoted(b: &[u8], i: usize, eol: usize) -> Option<(usize, usize)> {
    let (len, q) = quote_at(b, i)?;
    let start = i + len;
    let escapes = len - 1;
    let mut run = 0;
    let mut j = start;
    while j < eol && b[j] != b'\n' {
        if b[j] == b'\\' {
            run += 1;
        } else {
            // The same number of backslashes closes it; pairs of escaped ones may stand before.
            if b[j] == q && run % (2 * (escapes + 1)) == escapes {
                return Some((start, j - escapes));
            }
            run = 0;
        }
        j += 1;
    }
    Some((start, boundary(b, j)))
}

/// The next character boundary at or after `i`.
fn boundary(b: &[u8], mut i: usize) -> usize {
    while i < b.len() && b[i] & 0xC0 == 0x80 {
        i += 1;
    }
    i
}

/// The next item of a list, after the comma at `comma`: where its quote opens (the items may be
/// on lines of their own, and be Python bytes). `None` when there is no quoted item, or it is a
/// key of its own (`"name": "X", "value": …`).
fn next_item(b: &[u8], comma: usize) -> Option<usize> {
    let mut j = comma + 1;
    while j < b.len() && j - comma < HARMLESS_MAX && b[j].is_ascii_whitespace() {
        j += 1;
    }
    if matches!(b.get(j), Some(b'b' | b'r' | b'f')) && quote_at(b, j + 1).is_some() {
        j += 1;
    }
    let len = quote_at(b, j)?.0;
    let (_, end) = quoted(b, j, b.len().min(j + 4096))?;
    let after = skip_blanks(b, (end + len).min(b.len()));
    (!matches!(b.get(after), Some(b':' | b'='))).then_some(j)
}

// ---------- private keys ----------

/// `-----BEGIN … PRIVATE KEY…-----` or the `END` of one: (first dash, after the last).
fn key_markers(s: &str, up: &str, word: &str) -> Spans {
    let b = s.as_bytes();
    let mut out = Spans::new();
    for (i, _) in up.match_indices(word) {
        let mut a = i;
        if a > 0 && b[a - 1] == b' ' {
            a -= 1;
        }
        let dashes_end = a;
        while a > 0 && b[a - 1] == b'-' && dashes_end - a < 8 {
            a -= 1;
        }
        if dashes_end - a < 4 {
            continue;
        }
        let from = i + word.len();
        let mut to = from;
        while to < b.len() && to - from < 80 && b[to] != b'\n' && !b[to..].starts_with(b"----") {
            to += 1;
        }
        let head = &b[from..to];
        if !head
            .windows(11)
            .any(|w| w.eq_ignore_ascii_case(b"PRIVATE KEY"))
        {
            continue;
        }
        while to < b.len() && b[to] == b'-' {
            to += 1;
        }
        out.push((a, to));
    }
    out
}

fn is_base64(c: u8) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, b'+' | b'/' | b'=')
}

fn private_keys(s: &str, spans: &mut Spans) {
    let up = s.to_ascii_uppercase();
    let begins = key_markers(s, &up, "BEGIN ");
    let ends = key_markers(s, &up, "END ");
    // Each BEGIN goes to the next END, or to the end of the text.
    let mut covered = 0;
    let mut next_end = 0;
    for &(a, after) in &begins {
        if a < covered {
            continue;
        }
        while next_end < ends.len() && ends[next_end].0 < after {
            next_end += 1;
        }
        covered = ends.get(next_end).map_or(s.len(), |e| e.1);
        spans.push((a, covered));
    }
    // An END with no BEGIN (the start was cut off): the key's lines before it.
    let blocks = spans.clone();
    let mut floor = 0;
    let mut block = 0;
    let b = s.as_bytes();
    for &(a, after) in &ends {
        while block < blocks.len() && blocks[block].1 <= a {
            floor = floor.max(blocks[block].1);
            block += 1;
        }
        if blocks.get(block).is_some_and(|k| k.0 <= a) {
            continue;
        }
        let mut pos = a;
        loop {
            let mut end = pos;
            loop {
                if end > floor && b[end - 1].is_ascii_whitespace() {
                    end -= 1;
                } else if end >= floor + 2
                    && b[end - 2] == b'\\'
                    && matches!(b[end - 1], b'n' | b'r')
                {
                    end -= 2;
                } else {
                    break;
                }
            }
            let mut start = end;
            while start > floor
                && b[start - 1] != b'\n'
                && !(start >= floor + 2
                    && b[start - 2] == b'\\'
                    && matches!(b[start - 1], b'n' | b'r'))
            {
                start -= 1;
            }
            let line = b[start..end].trim_ascii();
            // The first line of a key in a string: what follows its quote.
            if let Some(q) = line.iter().rposition(|&c| c == b'"')
                && q + 1 < line.len()
                && line[q + 1..].iter().all(|&c| is_base64(c))
            {
                pos = end - (line.len() - q - 1);
                break;
            }
            let of_key = !line.is_empty()
                && (line.iter().all(|&c| is_base64(c))
                    || line.starts_with(b"Proc-Type:")
                    || line.starts_with(b"DEK-Info:"));
            if !of_key {
                break;
            }
            pos = start;
        }
        spans.push((pos, after));
        floor = after;
    }
}

/// The lines of a text, a written `\n` ending one too.
fn pieces(s: &str) -> impl Iterator<Item = (usize, &str)> {
    let mut at = 0;
    s.split('\n').flat_map(move |line| {
        let start = at;
        at += line.len() + 1;
        let mut off = start;
        line.split("\\n").map(move |p| {
            let here = off;
            off += p.len() + 2;
            (here, p)
        })
    })
}

/// A whole line of base64: the body of a key or certificate.
fn base64_lines(s: &str, spans: &mut Spans) {
    for (at, line) in pieces(s) {
        let line = line.strip_suffix("\\r").unwrap_or(line);
        let lead = |c: char| c.is_whitespace() || "\"'+->|".contains(c);
        let inner = line.trim_start_matches(lead);
        let start = at + line.len() - inner.len();
        let inner = inner.trim_end_matches(|c: char| c.is_whitespace() || "\"',".contains(c));
        if inner.len() >= 60
            && inner.bytes().all(is_base64)
            && inner.bytes().any(|c| c.is_ascii_uppercase())
            && inner.bytes().any(|c| c.is_ascii_lowercase())
        {
            spans.push((start, start + inner.len()));
        }
    }
}

// ---------- what is plainly no secret ----------

/// Values that are plainly not a secret: nothing, a type name, a variable to be filled in.
fn harmless(v: &str) -> bool {
    if v.len() > HARMLESS_MAX {
        return false;
    }
    let v = v.trim_end_matches([',', ';', ')', '{', '}', ']', '.', ':']);
    if v.is_empty() || v.starts_with(REMOVED) || v == "&" || v.starts_with("&'") {
        return true;
    }
    if v.starts_with("Option<") || v.starts_with("Vec<") {
        return true;
    }
    const WORDS: [&str; 18] = [
        "None",
        "null",
        "nil",
        "undefined",
        "true",
        "false",
        "String",
        "str",
        "&str",
        "&String",
        "string",
        "bool",
        "boolean",
        "number",
        "u32",
        "u64",
        "usize",
        "[removed",
    ];
    WORDS.contains(&v) || is_variable(v)
}

/// `$NAME`, `$name` or `${name}`: the text names where the value is, not the value.
fn is_variable(v: &str) -> bool {
    let Some(name) = v.strip_prefix('$') else {
        return false;
    };
    let braced = name.strip_prefix('{').map(|n| n.trim_end_matches('}'));
    let name = braced.unwrap_or(name);
    let word = |c: u8| c.is_ascii_alphanumeric() || c == b'_';
    !name.is_empty()
        && name.bytes().all(word)
        && (braced.is_some()
            || !name.bytes().any(|c| c.is_ascii_lowercase())
            || !name.bytes().any(|c| c.is_ascii_uppercase()))
}

/// `Bearer <x>` and `Basic <x>` wherever they are.
fn schemes(s: &str, low: &str, spans: &mut Spans) {
    let b = s.as_bytes();
    for scheme in ["bearer ", "basic "] {
        for (i, _) in low.match_indices(scheme) {
            if i > 0 && b[i - 1].is_ascii_alphanumeric() {
                continue;
            }
            let mut a = skip_blanks(b, i + scheme.len());
            a += quote_at(b, a).map_or(0, |q| q.0);
            let mut z = a;
            while z < b.len() && (b[z].is_ascii_alphanumeric() || b"._~+/=-".contains(&b[z])) {
                z += 1;
            }
            let value = s[a..z].trim_end_matches('.');
            // Prose ("Bearer authentication", "Basic Usage") is left alone.
            let telling = if scheme == "bearer " {
                !value.bytes().all(|c| c.is_ascii_lowercase())
            } else {
                value
                    .bytes()
                    .skip(1)
                    .any(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || b"+/=".contains(&c))
            };
            if value.len() >= 8 && telling {
                spans.push((a, a + value.len()));
            }
        }
    }
}

// ---------- name = value ----------

#[derive(Clone, Copy, PartialEq)]
enum Named {
    /// The name says its value is a secret.
    Strong,
    /// It may be: only a value that looks like one goes.
    Weak,
}

/// The words of `api_key`, `apiKey`, `API-KEY` and `api.key`, in lower case.
fn words(name: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut word = String::new();
    let b = name.as_bytes();
    for (i, &c) in b.iter().enumerate() {
        if !c.is_ascii_alphanumeric() {
            if !word.is_empty() {
                out.push(std::mem::take(&mut word));
            }
            continue;
        }
        let hump = c.is_ascii_uppercase()
            && i > 0
            && (b[i - 1].is_ascii_lowercase()
                || (b[i - 1].is_ascii_uppercase()
                    && b.get(i + 1).is_some_and(u8::is_ascii_lowercase)));
        if hump && !word.is_empty() {
            out.push(std::mem::take(&mut word));
        }
        word.push(c.to_ascii_lowercase() as char);
    }
    if !word.is_empty() {
        out.push(word);
    }
    out
}

fn named(words: &[String]) -> Option<Named> {
    let flat = words.concat();
    const STRONG: [&str; 14] = [
        "password",
        "passwd",
        "passphrase",
        "pwd",
        "secret",
        "token",
        "apikey",
        "accesskey",
        "privatekey",
        "credential",
        "authkey",
        "authorization",
        "cookie",
        "signingkey",
    ];
    // Short enough to be part of other words, so only as a word of their own.
    let short = |w: &String| {
        matches!(
            w.as_str(),
            "pass" | "pw" | "passcode" | "jwt" | "dsn" | "otp"
        )
    };
    if STRONG.iter().any(|w| flat.contains(w)) || words.iter().any(short) {
        return Some(Named::Strong);
    }
    let last = words.last()?.as_str();
    let weak = matches!(last, "key" | "keys" | "sig" | "signature" | "pat")
        || words.iter().any(|w| w == "auth")
        || flat.ends_with("key");
    weak.then_some(Named::Weak)
}

/// A count such as `max_tokens: 4000`.
fn counted(words: &[String], value: &str) -> bool {
    let value = value.trim_end_matches([',', ';', ')', '}', ']', '.']);
    !value.is_empty()
        && value.bytes().all(|c| c.is_ascii_digit())
        && words.iter().any(|w| {
            matches!(
                w.as_str(),
                "tokens" | "count" | "len" | "length" | "max" | "min" | "ttl" | "limit" | "expiry"
            )
        })
}

/// The rest of a line after the word `pass` on its own, when it is about a test or a step, not a
/// password: an outcome, a number of tests, a shell sum, or the end of bold prose.
fn is_outcome(rest: &str) -> bool {
    if rest.starts_with("$((") || rest.starts_with("**") {
        return true;
    }
    let quoted = rest.starts_with(['"', '\'']);
    let body = rest.trim_start_matches(['"', '\'']);
    let word = body
        .bytes()
        .take(8)
        .take_while(u8::is_ascii_alphanumeric)
        .count();
    let (word, after) = body.split_at(word);
    let number =
        !quoted && !word.is_empty() && word.len() <= 6 && word.bytes().all(|c| c.is_ascii_digit());
    if !(number || matches!(word, "pass" | "fail" | "skip")) {
        return false;
    }
    let after = after.trim_start_matches(['"', '\'']);
    let closers = |v: &str| v.len() <= 8 && v.bytes().all(|c| b",;)]}. ".contains(&c));
    // Or the next count: `12, "fail": 0}` and `0; fail=0`.
    let next = || {
        let v = after.strip_prefix([',', ';'])?.trim_start();
        let v = v.strip_prefix('"').unwrap_or(v);
        let name = v
            .bytes()
            .take(20)
            .take_while(|c| c.is_ascii_alphabetic() || *c == b'_')
            .count();
        let v = v[name..].strip_prefix('"').unwrap_or(&v[name..]);
        (name > 0 && v.starts_with([':', '='])).then_some(())
    };
    // `"pass" : "fail"`, as a choice between the two.
    let other = after.trim_start().strip_prefix(':').is_some_and(|v| {
        let v = v.trim_start().trim_start_matches(['"', '\'']);
        v.starts_with("fail") && closers(v[4..].trim_start_matches(['"', '\'']))
    });
    closers(after) || next().is_some() || other
}

/// A type, or the word for no value: all that may follow a secret's name and stay.
fn is_type(v: &str) -> bool {
    const WORDS: [&str; 24] = [
        "None",
        "null",
        "nil",
        "undefined",
        "true",
        "false",
        "String",
        "str",
        "&str",
        "&String",
        "&'static str",
        "string",
        "bool",
        "boolean",
        "number",
        "u32",
        "u64",
        "usize",
        "Option<String>",
        "Option<&str>",
        "Option<&'static str>",
        "Vec<String>",
        "Vec<u8>",
        "[removed",
    ];
    WORDS.contains(&v) || is_variable(v)
}

/// Whether the whole rest of a line after a name says nothing secret: nothing but closing
/// marks, a type (also in a signature), `$NAME`, a count, or for `PWD` a folder.
fn plain(rest: &str, words: &[String], folder: bool) -> bool {
    if rest.len() > HARMLESS_MAX {
        return false;
    }
    let mut v = rest.trim_end();
    // A lone quote, or three, opens a string that goes on.
    if matches!(v, "\"" | "'" | "`") || v.starts_with("\"\"\"") || v.starts_with("'''") {
        return false;
    }
    // `&str) -> bool {`; a bracket on its own opens a value.
    if let Some(head) = v.strip_suffix('{').map(str::trim_end)
        && (head.ends_with(')') || head.contains("->"))
    {
        v = head;
    }
    if let Some((before, returns)) = v.rsplit_once("->")
        && is_type(returns.trim())
    {
        v = before.trim_end();
    }
    v = v
        .trim_end_matches([',', ';', ')', ']', '}', '.', ':', ' ', '"', '\'', '`'])
        .trim_start();
    if let Some((kind, value)) = v.split_once(" = ") {
        return is_type(kind) && is_type(value);
    }
    v.is_empty() || is_type(v) || counted(words, v) || (folder && is_path(v))
}

fn weak_looks_secret(value: &str) -> bool {
    value.len() >= 8 && !value.bytes().all(|c| c.is_ascii_lowercase())
}

/// The quote `line` leaves open, three in a row for a triple one. A quote after a letter or a
/// digit, as in `it's`, opens nothing.
fn open_quote(line: &[u8]) -> Option<&[u8]> {
    let mut open: Option<&[u8]> = None;
    let mut i = 0;
    while i < line.len() {
        let c = line[i];
        if c == b'\\' {
            i += 2;
            continue;
        }
        if let Some(q) = open {
            if line[i..].starts_with(q) {
                open = None;
                i += q.len();
                continue;
            }
        } else if matches!(c, b'"' | b'\'' | b'`') {
            let triple = c != b'`' && line[i..].starts_with(&[c, c, c]);
            let word = |k: usize| line[k].is_ascii_alphanumeric();
            // `f"…"`, `b'…'` and the like start a string too.
            let opens = i == 0
                || !word(i - 1)
                || (b"rbfu".contains(&line[i - 1]) && (i == 1 || !word(i - 2)));
            if triple || opens {
                let len = if triple { 3 } else { 1 };
                open = Some(&line[i..i + len]);
                i += len;
                continue;
            }
        }
        i += 1;
    }
    open
}

/// Where the line starting at `from` ends.
fn line_end(b: &[u8], from: usize) -> usize {
    b[from..]
        .iter()
        .position(|&c| c == b'\n')
        .map_or(b.len(), |n| from + n)
}

/// Where a value starting at `from`, on the line ending at `end`, stops: at the line's end,
/// further only for an open quote or bracket, a line that says it goes on, and a chained call
/// on the next one. At most [`OPEN_LINES`] lines further.
fn goes_on(b: &[u8], mut from: usize, mut end: usize, own: usize) -> usize {
    let mut left = OPEN_LINES;
    while left > 0 && end < b.len() {
        if let Some(q) = open_quote(&b[from..end]) {
            while left > 0 && end < b.len() {
                left -= 1;
                from = end + 1;
                end = line_end(b, from);
                if b[from..end].windows(q.len()).any(|w| w == q) {
                    break;
                }
            }
        }
        let line = b[from..end].trim_ascii_end();
        let next = end + 1;
        if next > b.len() {
            break;
        }
        if matches!(line.last(), Some(b'(' | b'[' | b'{')) {
            // To the line that closes it, no further in than the name's.
            while left > 0 && end < b.len() {
                left -= 1;
                from = end + 1;
                end = line_end(b, from);
                let text = b[from..end].trim_ascii_start();
                if matches!(text.first(), Some(b')' | b']' | b'}'))
                    && skip_blanks(b, from) - from <= own
                {
                    break;
                }
            }
            continue;
        }
        let runs_on = [&b"\\"[..], b"||", b"??", b"&&", b"+", b"="]
            .iter()
            .any(|mark| line.ends_with(mark));
        let at = skip_blanks(b, next);
        let chained = at - next > own
            && [&b"."[..], b"||", b"??", b"+ ", b"or "]
                .iter()
                .any(|mark| b[at..].starts_with(mark));
        if !(runs_on || chained) {
            break;
        }
        left -= 1;
        from = next;
        end = line_end(b, from);
    }
    end
}

/// The value after a secret's name, from `k` on the line ending at `line`: the rest of the line,
/// or the lines below when it starts there (a YAML block or list, a string or a bracket on the
/// next line). `own` is the indentation of the name's line. `None` when there is nothing.
fn value_span(b: &[u8], k: usize, line: usize, own: usize) -> Option<(usize, usize)> {
    let rest = b[k..line].trim_ascii_end();
    let block = rest.len() <= 4
        && matches!(rest.first(), Some(b'|' | b'>'))
        && rest[1..]
            .iter()
            .all(|c| c.is_ascii_digit() || matches!(c, b'+' | b'-'));
    if !(rest.is_empty() || block) {
        return Some((k, goes_on(b, k, line, own)));
    }
    let (mut end, mut last) = (line, line);
    let mut first = true;
    for _ in 0..BLOCK_LINES {
        if end >= b.len() {
            break;
        }
        let next = end + 1;
        end = line_end(b, next);
        let text = b[next..end].trim_ascii();
        if text.is_empty() {
            continue;
        }
        let at = skip_blanks(b, next);
        let indent = at - next;
        if first && !block && matches!(text[0], b'"' | b'\'' | b'`' | b'(' | b'[' | b'{') {
            return Some((line + 1, goes_on(b, at, end, own)));
        }
        let item = !block && (text == b"-" || text.starts_with(b"- ")) && indent >= own;
        if !(indent > own || item) {
            break;
        }
        first = false;
        last = end;
    }
    (last > line).then_some((line + 1, last))
}

/// `src/token.rs:12:5`: a file and a line in it, not a name and its value.
fn is_line_reference(name: &str, after_colon: &[u8]) -> bool {
    const ENDINGS: [&str; 34] = [
        "rs", "js", "ts", "jsx", "tsx", "mjs", "cjs", "py", "go", "java", "kt", "rb", "php", "c",
        "h", "cc", "cpp", "hpp", "cs", "swift", "sh", "ps1", "md", "json", "toml", "yaml", "yml",
        "sql", "html", "css", "vue", "svelte", "txt", "lock",
    ];
    let digits = |at: usize| {
        after_colon[at..]
            .iter()
            .take(9)
            .take_while(|c| c.is_ascii_digit())
            .count()
    };
    if !name
        .rsplit_once('.')
        .is_some_and(|(_, end)| ENDINGS.contains(&end))
    {
        return false;
    }
    let mut end = digits(0);
    if end == 0 || end > 8 {
        return false;
    }
    if after_colon.get(end) == Some(&b':') {
        let column = digits(end + 1);
        if column > 0 {
            end += 1 + column;
        }
    }
    after_colon
        .get(end)
        .is_none_or(|c| !c.is_ascii_alphanumeric() && *c != b'_')
}

/// A folder or a file by its whole path, which a setting such as `PWD` or `SSH_AUTH_SOCK` holds.
fn is_path(v: &str) -> bool {
    let b = v.as_bytes();
    let rooted = b.first() == Some(&b'/')
        || (b.len() > 2
            && b[0].is_ascii_alphabetic()
            && b[1] == b':'
            && matches!(b[2], b'/' | b'\\'));
    v.len() <= HARMLESS_MAX && rooted && !v.contains(['+', '='])
}

/// `KEY=value`, `key: value`, `"key": "value"`, `--token value`, `<password>x</password>`. After
/// a name that says "secret", everything to the end of the line goes, and no attempt is made to
/// find where the value stops. After a name that only may, a value that looks like one goes.
fn named_values(s: &str, spans: &mut Spans) {
    let b = s.as_bytes();
    let in_name = |c: u8| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.');
    let mut eol = Eol::new(s);
    let mut line_start = 0;
    let mut covered = 0;
    let mut i = 0;
    while i < b.len() {
        if !in_name(b[i]) {
            if b[i] == b'\n' {
                line_start = i + 1;
            }
            i += 1;
            continue;
        }
        let (mut a, mut z) = (i, i);
        while z < b.len() && in_name(b[z]) {
            z += 1;
        }
        i = z;
        // The letter of a written `\n` or `\t` is not part of the name.
        if a > 0 && b[a - 1] == b'\\' && matches!(b[a], b'n' | b't' | b'r') {
            a += 1;
        }
        if a < covered || a >= z || z - a > 128 {
            continue;
        }
        let name = s[a..z].trim_end_matches('.');
        let words = words(name);
        let Some(mut kind) = named(&words) else {
            continue;
        };
        let before = &b[a.saturating_sub(8)..a];
        if words.len() == 1
            && words[0] == "key"
            && [&b"api "[..], b"access ", b"private "].iter().any(|w| {
                before.len() >= w.len() && before[before.len() - w.len()..].eq_ignore_ascii_case(w)
            })
        {
            kind = Named::Strong;
        }
        let strong = kind == Named::Strong;
        // `pass` alone is as often a test's outcome as a password.
        let bare_pass = words == ["pass"] && !name.starts_with('-');
        // A name that is a setting for where the session is, not for a secret.
        let folder = matches!(name, "PWD" | "OLDPWD") || !strong;
        // At the start of a line, but for indentation, list marks, quotes and `export`.
        let lead = &s[line_start.min(a)..a];
        let starts_line = lead.len() <= 60
            && lead
                .trim_start_matches(|c: char| c.is_whitespace() || "-+>\"'$".contains(c))
                .trim_start_matches("export ")
                .trim_start_matches("set ")
                .trim_start_matches("env:")
                .is_empty();
        let mut k = z;
        let closed = quote_at(b, k);
        k += closed.map_or(0, |q| q.0);
        if b.get(k) == Some(&b']') {
            k += 1;
        }
        let after_name = k;
        let blank = skip_blanks(b, k);
        let spaced = blank > k;
        let wide = blank - k;
        k = blank;
        // TypeScript's `password?: string` and `password!: string`.
        if matches!(b.get(k), Some(b'?' | b'!')) && b.get(k + 1) == Some(&b':') {
            k += 1;
        }
        let rest = &b[k..];
        let mut colon = false;
        if rest.starts_with(b"::") {
            continue;
        } else if let Some(op) = [&b"==="[..], b"!==", b"=>", b":=", b"==", b"!=", b"+="]
            .iter()
            .find(|op| rest.starts_with(op))
        {
            k += op.len();
        } else if rest.starts_with(b"=") || rest.starts_with(b":") {
            if k == z && rest[0] == b':' && is_line_reference(name, &rest[1..]) {
                continue;
            }
            colon = rest[0] == b':';
            k += 1;
        } else if rest.starts_with(b",") && closed.is_some() {
            let Some(item) = next_item(b, k) else {
                continue;
            };
            k = item;
        } else if spaced && name.starts_with('-') {
            // A flag: what follows is its value.
        } else if spaced && !bare_pass && quote_at(b, k).is_some() {
            // `PASSWORD 'x'`, as SQL has it.
        } else if strong && declares(&b[k..b.len().min(k + 64)], spaced) {
            // `password string = …`, `password[] = …`: a type stands before the value.
            k = after_name;
        } else if rest.starts_with(b">") && a > 0 && b[a - 1] == b'<' {
            k += 1;
            let near = &b[k..b.len().min(k + 64)];
            if let Some(n) = near.windows(2).position(|w| w == b"</")
                && std::str::from_utf8(&near[..n]).is_ok_and(|v| harmless(v.trim()))
            {
                continue;
            }
        } else if strong
            && starts_line
            && wide >= 2
            && name.bytes().any(|c| c.is_ascii_uppercase())
            && !name.bytes().any(|c| c.is_ascii_lowercase())
        {
            // PowerShell's table of variables, `DB_PASSWORD      value`. A narrow gap before
            // several words is prose.
            if wide < 4 && s[k..eol.at(k)].trim_end().contains(char::is_whitespace) {
                continue;
            }
        } else {
            continue;
        }
        k = skip_blanks(b, k);
        let line = eol.at(k);
        let own = skip_blanks(b, line_start) - line_start;
        if strong {
            // Only the whole rest of the line can be plainly harmless, and it is short then.
            if line > k && line - k <= HARMLESS_MAX {
                let rest = s[k..line].trim_end();
                if plain(rest, &words, folder) || (bare_pass && is_outcome(rest)) {
                    continue;
                }
                // `PASS: what was tested`, as shell test suites print.
                if name == "PASS" && colon && starts_line && rest.contains(' ') {
                    continue;
                }
            } else if (bare_pass && is_outcome(&s[k..boundary(b, (k + 64).min(line))]))
                || (name == "PASS" && colon && starts_line)
            {
                continue;
            }
            if let Some((from, to)) = value_span(b, k, line, own) {
                spans.push((from, to));
                covered = to;
            }
            continue;
        }
        // It only may be a secret. Pretty-printed JSON puts a string on the line after its name.
        if b.get(k) == Some(&b'\n') && quote_at(b, skip_blanks(b, k + 1)).is_some() {
            k = skip_blanks(b, k + 1);
        }
        if matches!(b.get(k), Some(b'b' | b'r' | b'f')) && quote_at(b, k + 1).is_some() {
            k += 1;
        }
        let line = eol.at(k);
        if colon && line - k <= 4 && matches!(b.get(k), Some(b'|' | b'>')) {
            if let Some((from, to)) = value_span(b, k, line, own) {
                spans.push((from, to));
                covered = to;
            }
            continue;
        }
        if matches!(b.get(k), Some(b'{' | b'[')) {
            continue;
        }
        let inside = quoted(b, k, line);
        let (from, to) = inside.unwrap_or_else(|| {
            // At the start of a line the value is the rest of it, spaces and all.
            let query = a > 0 && matches!(b[a - 1], b'?' | b'&');
            let mut to = k;
            while to < line {
                let c = b[to];
                let closes_quote = matches!(c, b'"' | b'\'' | b'`')
                    && b.get(to + 1)
                        .is_none_or(|n| n.is_ascii_whitespace() || b",;)}]".contains(n));
                if closes_quote
                    || (query && matches!(c, b'&' | b'#'))
                    || (c.is_ascii_whitespace() && (!starts_line || query))
                {
                    break;
                }
                to += 1;
            }
            (k, to)
        });
        let mut value = &s[from..to];
        if inside.is_none() {
            value = value.trim_end().trim_end_matches([',', ';', ')', '}', ']']);
        }
        if value.is_empty()
            || harmless(value)
            || counted(&words, value)
            || is_path(value)
            || !weak_looks_secret(value)
        {
            continue;
        }
        spans.push((from, from + value.len()));
        covered = from + value.len();
    }
}

/// Whether a type comes between a name and `=`: Go's `password string = …`, C's `password[] = …`.
fn declares(next: &[u8], spaced: bool) -> bool {
    let after = if next.first() == Some(&b'[') && next.get(1) != Some(&b']') {
        next.iter().position(|&c| c == b']').map(|n| n + 1)
    } else if spaced || next.first() == Some(&b'[') {
        ["[]string", "[]byte", "[]", "*string", "string", "String"]
            .iter()
            .find(|t| next.starts_with(t.as_bytes()))
            .map(|t| t.len())
    } else {
        None
    };
    after.is_some_and(|n| {
        let rest = next[n..].trim_ascii_start();
        rest.first() == Some(&b'=') && rest.get(1) != Some(&b'=')
    })
}

// ---------- a name and a value in two fields ----------

/// Where the value of the field whose key ends at `j` starts: past its quote, `:` or `=`.
fn after_key(b: &[u8], mut j: usize) -> Option<usize> {
    j = skip_blanks(b, j + quote_at(b, j).map_or(0, |q| q.0));
    matches!(b.get(j), Some(b':' | b'=')).then(|| skip_blanks(b, j + 1))
}

/// Whether the field's value at `j` is one name that says "secret".
fn names_a_secret(s: &str, mut j: usize) -> bool {
    let b = s.as_bytes();
    if b.get(j) == Some(&b'\n') {
        j = skip_blanks(b, j + 1);
    }
    j += quote_at(b, j).map_or(0, |q| q.0);
    let len = b[j..b.len().min(j + 129)]
        .iter()
        .take_while(|&&c| c.is_ascii_alphanumeric() || b"_-.".contains(&c))
        .count();
    len <= 128 && named(&words(&s[j..j + len])) == Some(Named::Strong)
}

/// `{"name": "DB_PASSWORD", "value": "x"}` in either order and over lines, as in Kubernetes and
/// task definitions (`key` as `name` too). A field naming a secret takes the rest of its line,
/// and the value within three lines of it goes from there to the end of its line.
fn name_value_pairs(s: &str, low: &str, spans: &mut Spans) {
    const NEAR: usize = 3;
    let b = s.as_bytes();
    let starts_word = |i: usize| i == 0 || !(b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b'_');
    // Per line: where its first `value` starts, and where its first secret's name ends.
    let mut lines: Vec<(usize, Option<usize>, Option<usize>)> = vec![];
    let mut at = 0;
    for line in low.split('\n') {
        let end = at + line.len();
        let field = |key: &str| {
            line.match_indices(key)
                .filter(|&(i, _)| starts_word(at + i))
                .find_map(|(i, _)| after_key(b, at + i + key.len()))
        };
        let secret = ["name", "key"].iter().find_map(|key| {
            line.match_indices(key)
                .filter(|&(i, _)| starts_word(at + i))
                .filter_map(|(i, _)| after_key(b, at + i + key.len()))
                .find(|&j| names_a_secret(s, j))
        });
        lines.push((end, field("value"), secret));
        at = end + 1;
    }
    let mut done = 0;
    for (i, &(end, _, secret)) in lines.iter().enumerate() {
        let Some(name) = secret else {
            continue;
        };
        // What follows the name itself on its line.
        let mut after = name.min(end) + quote_at(b, name).map_or(0, |q| q.0);
        while after < end && (b[after].is_ascii_alphanumeric() || b"_-.".contains(&b[after])) {
            after += 1;
        }
        if b[after..end]
            .iter()
            .any(|&c| c.is_ascii_alphanumeric() || c == b'[')
        {
            spans.push((after, end));
        }
        // The values near it, each looked at once.
        for j in i.saturating_sub(NEAR).max(done)..lines.len().min(i + NEAR + 1) {
            let (end, value, _) = lines[j];
            done = j + 1;
            let Some(k) = value else { continue };
            let line = end.max(k);
            let start = if j == 0 { 0 } else { lines[j - 1].0 + 1 };
            let own = skip_blanks(b, start) - start;
            if let Some((from, to)) = value_span(b, k, line, own)
                && !(from == k && plain(&s[k..to], &[], false))
            {
                spans.push((from, to));
            }
        }
    }
}

// ---------- URLs ----------

/// `user:password@tcp(host)`, a database address with no scheme. A password there may hold
/// spaces and quotes, so it starts at the first `:` of what stands before on the line.
fn addresses(s: &str, spans: &mut Spans) {
    let b = s.as_bytes();
    for scheme in ["@tcp(", "@unix("] {
        // No run reaches back past the address before it.
        let mut floor = 0;
        for (at, _) in s.match_indices(scheme) {
            let mut a = at;
            while a > floor && at - a < 512 && b[a - 1] != b'\n' {
                a -= 1;
            }
            a = boundary(b, a);
            floor = at + 1;
            // Not the `:` of `dsn := …`, `dsn: …` or `scheme://`.
            let colon = (a..at).find(|&i| b[i] == b':' && !b" =/".contains(&b[i + 1]));
            if let Some(colon) = colon
                && &s[colon + 1..at] != REMOVED
            {
                spans.push((colon + 1, at));
            }
        }
    }
}

/// `scheme://user:password@host` and `scheme://token@host`: everything before the `@`.
fn urls(s: &str, spans: &mut Spans) {
    let b = s.as_bytes();
    let ends = |c: u8| c.is_ascii_whitespace() || b"\"'<>`".contains(&c);
    // The end of the run being looked at and its last `@`: found once for all of its `://`.
    let (mut run_end, mut last_at) = (0, None);
    let mut covered = 0;
    for (i, _) in s.match_indices("://") {
        let a = i + 3;
        if i < covered {
            continue;
        }
        if a > run_end {
            run_end = a;
            last_at = None;
            while run_end < b.len() && !ends(b[run_end]) {
                if b[run_end] == b'@' {
                    last_at = Some(run_end);
                }
                run_end += 1;
            }
        }
        let Some(at) = last_at.filter(|&at| at >= a) else {
            continue;
        };
        let user = &b[a..at];
        let secret = match user.iter().position(|c| b"/?#".contains(c)) {
            None => true,
            // Odd characters in a password, not a port followed by a path with an `@`: digits
            // are a port after a host such as `a.b` or `localhost`, or when the `@` starts a
            // part of the path (`/@scope/pkg`).
            Some(slash) => user[..slash]
                .iter()
                .position(|&c| c == b':')
                .is_some_and(|c| {
                    let host = &user[..c];
                    !user[c + 1..slash].iter().all(u8::is_ascii_digit)
                        || (!host.contains(&b'.') && host != b"localhost" && b[at - 1] != b'/')
                }),
        };
        if secret {
            spans.push((a, at));
            covered = at;
        }
    }
}

/// `?key=…`, `&sig=…` and the like.
fn query_values(s: &str, spans: &mut Spans) {
    const NAMES: [&str; 12] = [
        "token",
        "key",
        "sig",
        "signature",
        "accesstoken",
        "refreshtoken",
        "code",
        "apikey",
        "auth",
        "secret",
        "password",
        "xamzsignature",
    ];
    let b = s.as_bytes();
    let mut covered = 0;
    for (i, c) in b.iter().enumerate() {
        if !matches!(c, b'?' | b'&') || i < covered {
            continue;
        }
        let mut a = i + 1;
        if b[a..].starts_with(b"amp;") {
            a += 4;
        }
        let mut z = a;
        while z < b.len() && z - a < 40 && (b[z].is_ascii_alphanumeric() || b"_-".contains(&b[z])) {
            z += 1;
        }
        if b.get(z) != Some(&b'=') || !NAMES.contains(&words(&s[a..z]).concat().as_str()) {
            continue;
        }
        let from = z + 1;
        let mut to = from;
        while to < b.len() && !b[to].is_ascii_whitespace() && !b"&#\"'<>`".contains(&b[to]) {
            to += 1;
        }
        let value = s[from..to].trim_end_matches([',', ';', ')', '.']);
        if !harmless(value) {
            spans.push((from, from + value.len()));
            covered = from + value.len();
        }
    }
}

// ---------- tokens known by their shape ----------

fn known_tokens(s: &str, spans: &mut Spans) {
    fn word(c: u8) -> bool {
        c.is_ascii_alphanumeric() || c == b'_' || c == b'-'
    }
    fn alnum(c: u8) -> bool {
        c.is_ascii_alphanumeric()
    }
    fn upper(c: u8) -> bool {
        c.is_ascii_uppercase() || c.is_ascii_digit()
    }
    fn dotted(c: u8) -> bool {
        word(c) || c == b'.'
    }
    fn path(c: u8) -> bool {
        word(c) || c == b'/'
    }
    type Class = fn(u8) -> bool;
    // (prefix, may follow a letter, shortest tail, tail's characters)
    const SHAPES: [(&str, bool, usize, Class); 32] = [
        ("ya29.", false, 16, dotted),
        ("discord.com/api/webhooks/", true, 8, path),
        ("discordapp.com/api/webhooks/", true, 8, path),
        ("ghp_", true, 10, word),
        ("gho_", true, 10, word),
        ("ghu_", true, 10, word),
        ("ghs_", true, 10, word),
        ("ghr_", true, 10, word),
        ("github_pat_", true, 10, word),
        ("glpat-", true, 10, word),
        ("sk-ant-", true, 8, word),
        ("sk-", false, 16, word),
        ("sk_live_", false, 8, word),
        ("sk_test_", false, 8, word),
        ("rk_live_", false, 8, word),
        ("rk_test_", false, 8, word),
        ("xoxa-", true, 8, word),
        ("xoxb-", true, 8, word),
        ("xoxe-", true, 8, word),
        ("xoxp-", true, 8, word),
        ("xoxr-", true, 8, word),
        ("xoxs-", true, 8, word),
        ("xapp-", true, 8, word),
        ("hooks.slack.com/services/", true, 8, path),
        ("npm_", false, 20, alnum),
        ("pypi-", false, 16, word),
        ("AIza", false, 20, word),
        ("hf_", false, 20, alnum),
        ("tskey-", false, 8, word),
        ("SG.", false, 16, dotted),
        ("AKIA", false, 16, upper),
        ("ASIA", false, 16, upper),
    ];
    let b = s.as_bytes();
    for (prefix, glued, min, class) in SHAPES {
        let mut covered = 0;
        for (a, _) in s.match_indices(prefix) {
            let after_letter =
                a > 0 && b[a - 1].is_ascii_alphabetic() && !(a >= 2 && b[a - 2] == b'\\');
            if a < covered || (!glued && after_letter) {
                continue;
            }
            let mut z = a + prefix.len();
            while z < b.len() && class(b[z]) {
                z += 1;
            }
            covered = z;
            if z - a - prefix.len() >= min {
                spans.push((a, z));
            }
        }
    }
    // A JSON web token.
    let mut covered = 0;
    for (a, _) in s.match_indices("eyJ") {
        if a < covered {
            continue;
        }
        let mut z = a;
        while z < b.len() && dotted(b[z]) {
            z += 1;
        }
        covered = z;
        if z - a >= 20 && s[a..z].trim_end_matches('.').contains('.') {
            spans.push((a, z));
        }
    }
}

/// 64 hex digits (hive's own token), or a long run of mixed letters and digits.
fn random_runs(s: &str, spans: &mut Spans) {
    fn runs(b: &[u8], class: fn(u8) -> bool, mut f: impl FnMut(usize, usize)) {
        let mut i = 0;
        while i < b.len() {
            if !class(b[i]) {
                i += 1;
                continue;
            }
            let a = i;
            while i < b.len() && class(b[i]) {
                i += 1;
            }
            f(a, i);
        }
    }
    let mixed = |v: &[u8]| {
        v.iter().any(u8::is_ascii_uppercase)
            && v.iter().any(u8::is_ascii_lowercase)
            && v.iter().any(u8::is_ascii_digit)
    };
    let b = s.as_bytes();
    runs(
        b,
        |c| c.is_ascii_hexdigit(),
        |a, z| {
            if z - a >= 64 {
                spans.push((a, z));
            }
        },
    );
    runs(
        b,
        |c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-',
        |a, z| {
            if z - a >= 32 && mixed(&b[a..z]) {
                spans.push((a, z));
            }
        },
    );
    // Standard base64: only with its `+` or `=`, so that paths stay.
    runs(
        b,
        |c| is_base64(c) || c == b'_' || c == b'-',
        |a, z| {
            let v = &b[a..z];
            if z - a >= 32 && mixed(v) && (v.contains(&b'+') || v.ends_with(b"=")) {
                spans.push((a, z));
            }
        },
    );
}

/// `curl -u user:password` (and `-uuser:password`), `sshpass -p password`, `mysql -ppassword`,
/// SQL's `IDENTIFIED BY` and a netrc's `password x`, on one line or its own. From the password
/// on, the rest of the line goes.
fn command_lines(s: &str, spans: &mut Spans) {
    let mut at = 0;
    // The last line that began like a netrc's.
    let mut netrc_at = None;
    for (n, line) in s.split('\n').enumerate() {
        let start = at;
        at += line.len() + 1;
        let end = start + line.trim_end().len();
        let mut take = |from: usize| {
            if from < end && !harmless(&s[from..end]) {
                spans.push((from, end));
            }
        };
        if let Some(i) = line.to_ascii_lowercase().find("identified by ") {
            take(start + i + "identified by ".len());
        }
        let mut first = line.split_whitespace();
        let alone = match (first.next(), first.next(), first.next()) {
            (Some("machine" | "login" | "account" | "default"), ..) => {
                netrc_at = Some(n);
                false
            }
            (Some("password"), Some(_), None) => netrc_at.is_some_and(|m| n - m <= 4),
            _ => false,
        };
        let curl = line.contains("curl");
        let sshpass = line.contains("sshpass");
        let mysql = line.contains("mysql") || line.contains("mariadb");
        let netrc = alone || (line.contains("login ") && line.contains("password "));
        if !(curl || sshpass || mysql || netrc) {
            continue;
        }
        let mut last = "";
        let mut off = start;
        for word in line.split([' ', '\t']) {
            let here = off;
            off += word.len() + 1;
            if word.is_empty() {
                continue;
            }
            let bare = word.trim_start_matches(['"', '\'', '`']);
            let from = here + word.len() - bare.len();
            let user_flag = last == "--user"
                || last == "--proxy-user"
                || (last.len() < 6
                    && last.starts_with('-')
                    && !last.starts_with("--")
                    && last.ends_with(['u', 'U']));
            let joined = ["--user=", "--proxy-user=", "-u", "-U"]
                .iter()
                .find(|flag| bare.starts_with(**flag) && bare.len() > flag.len());
            if curl && (user_flag || joined.is_some()) {
                // The `:` may come after a space in a quoted user name.
                let value = from + joined.filter(|_| !user_flag).map_or(0, |f| f.len());
                let near = &s.as_bytes()[value..end.max(value).min(value + 128)];
                if let Some(c) = near.iter().position(|&c| c == b':') {
                    take(value + c + 1);
                    break;
                }
            } else if (sshpass && last == "-p") || (netrc && last == "password") {
                take(here);
                break;
            } else if (mysql || sshpass) && bare.len() > 2 && bare.starts_with("-p") {
                take(from + 2);
                break;
            }
            last = word;
        }
    }
}
