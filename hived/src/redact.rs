//! Removes passwords, keys and tokens from text before hived keeps it
//! (docs/components/handover.md#task-records). Hand-written, linear in the text's length.
//! It errs towards removing: a record with a gap is better than one with a secret.
//!
//! Each detector marks byte ranges to remove; they are merged and replaced by [`REMOVED`].
//! A scan that can find nothing is bounded, so that none reads the same bytes over and over.

/// What stands where something was removed.
pub const REMOVED: &str = "[removed]";

/// How far a bracket or a triple quote is followed; what is left open is removed to here.
const CAP_LINES: usize = 200;
const CAP_BYTES: usize = 16 * 1024;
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
    headers(s, &low, &mut spans);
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
/// A triple quote runs to its match over lines, up to the cap.
fn quoted(b: &[u8], i: usize, eol: usize) -> Option<(usize, usize)> {
    let (len, q) = quote_at(b, i)?;
    if len == 1 && q != b'`' && b.get(i + 1) == Some(&q) && b.get(i + 2) == Some(&q) {
        let start = i + 3;
        let mut lines = 0;
        let mut j = start;
        while j < b.len() && j - start < CAP_BYTES && lines <= CAP_LINES {
            if b[j..].starts_with(&[q, q, q]) {
                break;
            }
            lines += usize::from(b[j] == b'\n');
            j += 1;
        }
        return Some((start, boundary(b, j)));
    }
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
    let (_, end) = quoted(b, j, b.len().min(j + CAP_BYTES))?;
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

// ---------- headers ----------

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

/// The whole value of a header that carries a secret.
fn headers(s: &str, low: &str, spans: &mut Spans) {
    const NAMES: [&str; 5] = [
        "authorization",
        "cookie",
        "x-hive-token",
        "x-api-key",
        "x-auth-token",
    ];
    let b = s.as_bytes();
    for name in NAMES {
        let mut eol = Eol::new(s);
        let mut covered = 0;
        for (i, _) in low.match_indices(name) {
            let mut j = i + name.len();
            if i < covered
                || b.get(j)
                    .is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'_')
            {
                continue;
            }
            let mut head = i;
            while head > 0
                && i - head < 24
                && (b[head - 1].is_ascii_alphanumeric() || b[head - 1] == b'-')
            {
                head -= 1;
            }
            let around = head
                .checked_sub(1)
                .map(|k| b[k])
                .filter(|c| matches!(c, b'"' | b'\''));
            let closed = quote_at(b, j);
            j += closed.map_or(0, |q| q.0);
            j = skip_blanks(b, j);
            let comma = match &b[j.min(b.len())..] {
                [b':', b':', ..] => continue,
                [b'=', b'>', ..] => {
                    j += 2;
                    false
                }
                [b':' | b'=', ..] => {
                    j += 1;
                    false
                }
                [b',', ..] if closed.is_some() => {
                    let Some(item) = next_item(b, j) else {
                        continue;
                    };
                    j = item;
                    true
                }
                _ => continue,
            };
            j = skip_blanks(b, j);
            let line = eol.at(j);
            // A type or a variable in code: told from the first word, without reading the line.
            let mut w = j;
            while w < line && !b[w].is_ascii_whitespace() && Some(b[w]) != around {
                w += 1;
            }
            let first = &s[j..w];
            let ends = {
                let next = skip_blanks(b, w);
                next >= line || b[next] == b'\r' || Some(b[next]) == around
            };
            if quote_at(b, j).is_none()
                && !first.is_empty()
                && (ends || first.ends_with([',', ';', ')', '{']))
                && harmless(first)
            {
                continue;
            }
            let (a, z) = if let Some(inside) = quoted(b, j, line) {
                inside
            } else {
                let mut z = j;
                while z < line
                    && Some(b[z]) != around
                    && !(b[z] == b'\\' && matches!(b.get(z + 1), Some(b'n' | b'r')))
                {
                    z += 1;
                }
                (j, z)
            };
            // A list's next item is always quoted.
            debug_assert!(!comma || quote_at(b, j).is_some());
            let value = s[a..z].trim_end();
            if value.is_empty() || harmless(value) && !value.contains(char::is_whitespace) {
                continue;
            }
            spans.push((a, a + value.len()));
            covered = a + value.len();
        }
    }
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

/// What follows the word `pass` on its own when it is about a test or a step, not a password:
/// an outcome, a shell sum, or a mark or a letter of prose.
fn is_outcome(value: &str) -> bool {
    let v = value.trim_end_matches([',', ';', ')', '}', ']', '.']);
    v.len() < 3 || matches!(v, "pass" | "fail" | "skip") || v.starts_with("$((")
}

fn weak_looks_secret(value: &str) -> bool {
    value.len() >= 8 && !value.bytes().all(|c| c.is_ascii_lowercase())
}

/// The bracket closing the one at `open`, else where the cap on lines and bytes falls. Brackets
/// inside quotes don't count.
fn closing(b: &[u8], open: usize) -> usize {
    let (o, c) = match b[open] {
        b'{' => (b'{', b'}'),
        b'[' => (b'[', b']'),
        _ => (b'(', b')'),
    };
    let end = b.len().min(open + CAP_BYTES);
    let (mut depth, mut lines, mut quote) = (0usize, 0, None);
    let mut i = open;
    while i < end {
        let x = b[i];
        if x == b'\n' {
            lines += 1;
            if lines > CAP_LINES {
                return i;
            }
            quote = None;
        } else if x == b'\\' && b.get(i + 1) != Some(&b'\n') {
            i += 1;
        } else if let Some(q) = quote {
            if x == q {
                quote = None;
            }
        } else if matches!(x, b'"' | b'\'' | b'`') {
            quote = Some(x);
        } else if x == o {
            depth += 1;
        } else if x == c {
            depth -= 1;
            if depth == 0 {
                return i;
            }
        }
        i += 1;
    }
    boundary(b, end)
}

/// After `name:`, a type and then `=`: where the value starts. `&str = "x"`,
/// `string | null = 'x'`, `Option<&'static str> = Some("x")`.
fn after_type(s: &str, k: usize, line: usize) -> Option<usize> {
    let b = s.as_bytes();
    let first = b[k..line]
        .iter()
        .take(16)
        .take_while(|c| c.is_ascii_alphanumeric() || **c == b'_')
        .count();
    let known = matches!(
        &b[k..k + first],
        b"String"
            | b"str"
            | b"string"
            | b"number"
            | b"bool"
            | b"char"
            | b"Option"
            | b"Vec"
            | b"Box"
            | b"Arc"
            | b"Cow"
            | b"Secret"
            | b"SecretString"
    );
    if !known && b.get(k) != Some(&b'&') {
        return None;
    }
    let mut depth = 0usize;
    for i in k..line.min(k + 200) {
        match b[i] {
            b'<' | b'[' | b'(' => depth += 1,
            b'>' | b']' | b')' => depth = depth.checked_sub(1)?,
            b'=' if depth == 0 => {
                return (!matches!(b.get(i + 1), Some(b'=' | b'>'))).then_some(i + 1);
            }
            b',' if depth > 0 => {}
            c if c.is_ascii_alphanumeric() || b"_&':|?. ".contains(&c) => {}
            _ => return None,
        }
    }
    None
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

/// `KEY=value`, `key: value`, `"key": "value"`, `--token value`, `<password>x</password>`.
fn named_values(s: &str, spans: &mut Spans) {
    let b = s.as_bytes();
    let in_name = |c: u8| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.');
    let mut eol = Eol::new(s);
    let mut line_start = 0;
    let mut covered = 0;
    // The next quote at or after a call's bracket, and how far no quote was found inside one:
    // both only move forward, so calls without a literal stay cheap.
    let (mut next_quote, mut plain_until) = (0, 0);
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
        let mut k = z;
        let closed = quote_at(b, k);
        k += closed.map_or(0, |q| q.0);
        if b.get(k) == Some(&b']') {
            k += 1;
        }
        let blank = skip_blanks(b, k);
        let spaced = blank > k;
        let wide = blank >= k + 2;
        k = blank;
        // TypeScript's `password?: string` and `password!: string`.
        if matches!(b.get(k), Some(b'?' | b'!')) && b.get(k + 1) == Some(&b':') {
            k += 1;
        }
        let rest = &b[k..];
        // At the start of a line, but for indentation, list marks, quotes and `export`.
        let lead = &s[line_start.min(a)..a];
        let starts_line = lead.len() <= 60
            && lead
                .trim_start_matches(|c: char| c.is_whitespace() || "-+>\"'$".contains(c))
                .trim_start_matches("export ")
                .trim_start_matches("set ")
                .trim_start_matches("env:")
                .is_empty();
        // A name that is a setting for where the session is, not for a secret.
        let folder = matches!(name, "PWD" | "OLDPWD") || kind == Named::Weak;
        let mut colon;
        if rest.starts_with(b"::") {
            continue;
        } else if rest.starts_with(b"===") || rest.starts_with(b"!==") {
            (k, colon) = (k + 3, false);
        } else if [&b"=>"[..], b":=", b"==", b"!=", b"+="]
            .iter()
            .any(|op| rest.starts_with(op))
        {
            (k, colon) = (k + 2, false);
        } else if rest.starts_with(b"=") || rest.starts_with(b":") {
            if k == z && rest[0] == b':' && is_line_reference(name, &rest[1..]) {
                continue;
            }
            (k, colon) = (k + 1, rest[0] == b':');
        } else if rest.starts_with(b",") && closed.is_some() {
            let Some(item) = next_item(b, k) else {
                continue;
            };
            (k, colon) = (item, false);
        } else if name.starts_with('-') && spaced && !rest.starts_with(b"-") {
            colon = false;
        } else if rest.starts_with(b">") && a > 0 && b[a - 1] == b'<' {
            let from = k + 1;
            let line = eol.at(from);
            let to = s[from..line].find("</").map_or(line, |n| from + n);
            if !harmless(s[from..to].trim()) {
                spans.push((from, to));
                covered = to;
            }
            continue;
        } else if wide
            && starts_line
            && kind == Named::Strong
            && name.bytes().any(|c| c.is_ascii_uppercase())
            && !name.bytes().any(|c| c.is_ascii_lowercase())
        {
            // PowerShell's table of variables: `DB_PASSWORD      value`.
            let value = s[k..eol.at(k)].trim_end();
            if !(value.contains(char::is_whitespace)
                || harmless(value)
                || (folder && is_path(value)))
            {
                spans.push((k, k + value.len()));
                covered = k + value.len();
            }
            continue;
        } else {
            continue;
        }
        k = skip_blanks(b, k);
        // `password: &str = "x"`: the type isn't the value, what follows `=` is.
        if colon && let Some(value) = after_type(s, k, eol.at(k)) {
            (k, colon) = (skip_blanks(b, value), false);
        }
        // Pretty-printed JSON puts a long string on the line after its name.
        if b.get(k) == Some(&b'\n') && quote_at(b, skip_blanks(b, k + 1)).is_some() {
            k = skip_blanks(b, k + 1);
        }
        if s[k..].starts_with(REMOVED) {
            continue;
        }
        if matches!(b.get(k), Some(b'b' | b'r' | b'f')) && quote_at(b, k + 1).is_some() {
            k += 1;
        }
        let line = eol.at(k);
        let rest_of_line = if line - k <= 16 {
            s[k..line].trim()
        } else {
            "-"
        };
        // A YAML block (`|`, `>-`, `|2+`…), the more indented lines below; or, under a strong
        // name, a list.
        let block = rest_of_line.starts_with(['|', '>'])
            && rest_of_line[1..]
                .bytes()
                .all(|c| c.is_ascii_digit() || matches!(c, b'+' | b'-'));
        let list = rest_of_line.is_empty() && kind == Named::Strong && starts_line;
        if colon && (block || list) {
            let indent = |at: usize| skip_blanks(b, at) - at;
            let own = indent(line_start);
            let mut end = line;
            let mut items = false;
            while end < b.len() {
                let next = end + 1;
                let to = s[next..].find('\n').map_or(b.len(), |n| next + n);
                let text = s[next..to].trim();
                if !text.is_empty() {
                    let item = list && (text == "-" || text.starts_with("- "));
                    let more = indent(next) > own && (block || items || item);
                    if !(more || (item && indent(next) >= own)) {
                        break;
                    }
                    items |= item;
                }
                end = to;
            }
            if list && !items {
                continue;
            }
            if end > line {
                spans.push((line + 1, end));
                covered = end;
            }
            continue;
        }
        // `pass` alone is as often a test's outcome as a password.
        let bare_pass = words == ["pass"] && !name.starts_with('-');
        if let Some((from, to)) = quoted(b, k, line) {
            let value = &s[from..to];
            let secret = !(value.is_empty()
                || value == REMOVED
                || is_variable(value)
                || counted(&words, value)
                || (bare_pass && is_outcome(value))
                || (folder && is_path(value)));
            if secret && (kind == Named::Strong || weak_looks_secret(value)) {
                spans.push((from, to));
                covered = to;
            }
            continue;
        }
        if matches!(b.get(k), Some(b'{' | b'[')) {
            if kind == Named::Strong {
                let end = closing(b, k);
                let inside = s[k + 1..end].replace(REMOVED, "");
                if inside.bytes().any(|c| c.is_ascii_alphanumeric()) {
                    spans.push((k + 1, end));
                }
                covered = end;
            }
            continue;
        }
        // A call or a tuple after a strong name: what is in its brackets, over lines too.
        if kind == Named::Strong {
            let mut open = k;
            while open < b.len()
                && open - k < 80
                && (b[open].is_ascii_alphanumeric() || b"_:.!<>&?".contains(&b[open]))
            {
                open += 1;
            }
            if b.get(open) == Some(&b'(') {
                if s[open + 1..].trim_start().starts_with(REMOVED) {
                    continue;
                }
                if next_quote < open {
                    next_quote = b[open..]
                        .iter()
                        .position(|&c| c == b'"' || c == b'\'')
                        .map_or(b.len(), |n| open + n);
                }
                if next_quote - open < CAP_BYTES && open >= plain_until {
                    let end = closing(b, open);
                    if next_quote < end {
                        spans.push((open + 1, end));
                        covered = end;
                        continue;
                    }
                    plain_until = end;
                }
            }
        }
        // `PASS: what was tested`, as shell test suites print, is no password.
        if name == "PASS"
            && colon
            && starts_line
            && s[k..line].trim_end().contains(char::is_whitespace)
        {
            continue;
        }
        // Unquoted. At the start of a line the value is the rest of it, spaces and all.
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
        let value = s[k..to].trim_end();
        let first = value.split_whitespace().next().unwrap_or("");
        let code = first == value
            || first.ends_with([',', ';', ')', '{'])
            || value.starts_with("&'static str");
        let value = value.trim_end_matches([',', ';', ')', '}', ']']);
        // `pass: 12` and `pass=0; fail=0` count tests.
        let number = first.trim_end_matches([',', ';', ')', '}', ']', '.']);
        let passed = bare_pass
            && (is_outcome(first)
                || (number.len() <= 6 && number.bytes().all(|c| c.is_ascii_digit())));
        if value.is_empty()
            || (code && harmless(first))
            || passed
            || counted(&words, value)
            || (folder && is_path(value))
        {
            continue;
        }
        if kind == Named::Strong || weak_looks_secret(value) {
            spans.push((k, k + value.len()));
            covered = k + value.len();
        }
    }
}

// ---------- a name and a value in two fields ----------

/// `name: X` or `value: x`, quoted or not: where the value is, and where to look for the next.
struct Field {
    from: usize,
    to: usize,
    end: usize,
    /// The value goes on past `to`.
    cut: bool,
}

/// The field whose key starts at `i`. An unquoted value of a YAML key is the rest of its line.
fn field(b: &[u8], low: &[u8], i: usize) -> Option<Field> {
    let name = low[i..].starts_with(b"name");
    if !name && !low[i..].starts_with(b"value") {
        return None;
    }
    let mut j = i + if name { 4 } else { 5 };
    let quoted_key = quote_at(b, j);
    j = skip_blanks(b, j + quoted_key.map_or(0, |q| q.0));
    if !matches!(b.get(j), Some(b':' | b'=')) {
        return None;
    }
    j = skip_blanks(b, j + 1);
    if b.get(j) == Some(&b'\n') && quote_at(b, skip_blanks(b, j + 1)).is_some() {
        j = skip_blanks(b, j + 1);
    }
    if matches!(b.get(j), Some(b'b' | b'r' | b'f')) && quote_at(b, j + 1).is_some() {
        j += 1;
    }
    if let Some((len, _)) = quote_at(b, j) {
        let (from, to) = quoted(b, j, b.len().min(j + CAP_BYTES))?;
        return Some(Field {
            from,
            to,
            end: (to + len).min(b.len()),
            cut: false,
        });
    }
    let stops: &[u8] = if name || quoted_key.is_some() {
        b",}]\r\n"
    } else {
        b"\r\n"
    };
    // A name is short; a value longer than this is followed to its end only once it matters.
    let cap = b.len().min(j + if name { 130 } else { 512 });
    let mut to = j;
    while to < cap
        && !stops.contains(&b[to])
        && !(b[to] == b'\\' && matches!(b.get(to + 1), Some(b'n' | b'r')))
    {
        to += 1;
    }
    let cut = to == cap && to < b.len() && !stops.contains(&b[to]);
    let to = boundary(b, to);
    Some(Field {
        from: j,
        to,
        end: to,
        cut,
    })
}

/// Past the separators between two fields (a comma, lines, indentation) and the next key's
/// opening quote: where that key starts.
fn next_key(b: &[u8], end: usize) -> usize {
    let mut j = end;
    while j < b.len() && j - end < HARMLESS_MAX {
        if b[j].is_ascii_whitespace() || b[j] == b',' {
            j += 1;
        } else if b[j] == b'\\' && matches!(b.get(j + 1), Some(b'n' | b'r' | b't')) {
            j += 2;
        } else {
            break;
        }
    }
    j + quote_at(b, j).map_or(0, |q| q.0)
}

/// The value of a field named like a secret goes to the end of what it holds.
fn take_value(s: &str, value: &Field, spans: &mut Spans) -> usize {
    let to = if value.cut {
        s[value.to..].find('\n').map_or(s.len(), |n| value.to + n)
    } else {
        value.to
    };
    let text = s[value.from..to].trim_end();
    if text.is_empty() || text == REMOVED || is_variable(text) {
        return 0;
    }
    spans.push((value.from, value.from + text.len()));
    value.from + text.len()
}

/// `{"name": "DB_PASSWORD", "value": "x"}` in either order and over lines, as in Kubernetes and
/// task definitions: the value of a field named like a secret.
fn name_value_pairs(s: &str, low: &str, spans: &mut Spans) {
    let b = s.as_bytes();
    let lb = low.as_bytes();
    let starts_word = |i: usize| i == 0 || !(b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b'_');
    // The names that say "secret" first: without one, no value is looked at.
    let names: Vec<(usize, Field)> = low
        .match_indices("name")
        .filter(|&(i, _)| starts_word(i))
        .filter_map(|(i, _)| Some((i, field(b, lb, i)?)))
        .filter(|(_, f)| {
            f.to - f.from <= 128 && named(&words(s[f.from..f.to].trim())) == Some(Named::Strong)
        })
        .collect();
    // Name, then value.
    let mut covered = 0;
    for (_, name) in &names {
        let j = next_key(b, name.end);
        if j < covered || j >= b.len() || !lb[j..].starts_with(b"value") {
            continue;
        }
        if let Some(value) = field(b, lb, j) {
            covered = covered.max(take_value(s, &value, spans));
        }
    }
    // Value, then name.
    let mut next = 0;
    let mut covered = 0;
    for (i, _) in low.match_indices("value") {
        while next < names.len() && names[next].0 <= i {
            next += 1;
        }
        let Some(&(key, _)) = names.get(next) else {
            break;
        };
        if i < covered || key - i > 4096 || !starts_word(i) {
            continue;
        }
        if let Some(value) = field(b, lb, i)
            && next_key(b, value.end) == key
        {
            covered = covered.max(take_value(s, &value, spans));
        }
    }
}

// ---------- URLs ----------

/// `user:password@tcp(host)`, a database address with no scheme.
fn addresses(s: &str, spans: &mut Spans) {
    let b = s.as_bytes();
    for scheme in ["@tcp(", "@unix("] {
        // No run reaches back past the address before it.
        let mut floor = 0;
        for (at, _) in s.match_indices(scheme) {
            let mut a = at;
            while a > floor && at - a < 512 && !b[a - 1].is_ascii_whitespace() {
                if matches!(b[a - 1], b'"' | b'\'' | b'`') {
                    break;
                }
                a -= 1;
            }
            a = boundary(b, a);
            floor = at + 1;
            let user = &s[a..at];
            if let Some(colon) = user.find(':')
                && !user.contains("://")
                && !matches!(&user[colon + 1..], "" | REMOVED)
            {
                spans.push((a + colon + 1, at));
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

/// `curl -u user:password` (and `-uuser:password`), `sshpass -p password`, `mysql -ppassword`
/// and a netrc's `password x`, on one line or its own.
fn command_lines(s: &str, spans: &mut Spans) {
    let mut at = 0;
    // The last line that began like a netrc's.
    let mut netrc_at = None;
    for (n, line) in s.split('\n').enumerate() {
        let start = at;
        at += line.len() + 1;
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
            let bare = word.trim_matches(['"', '\'', '`', '\r']);
            let from = here + word.find(bare).unwrap_or(0);
            let user_flag = last == "--user"
                || last == "--proxy-user"
                || (last.len() < 6
                    && last.starts_with('-')
                    && !last.starts_with("--")
                    && last.ends_with(['u', 'U']));
            let joined = ["--user=", "--proxy-user=", "-u", "-U"]
                .iter()
                .find_map(|flag| bare.strip_prefix(flag))
                .filter(|v| !v.is_empty());
            if curl && (user_flag || joined.is_some()) {
                let value = if user_flag {
                    bare
                } else {
                    joined.unwrap_or("")
                };
                if let Some(c) = value.find(':')
                    && !harmless(&value[c + 1..])
                {
                    let end = from + bare.len();
                    spans.push((end - value.len() + c + 1, end));
                }
            } else if ((sshpass && last == "-p") || (netrc && last == "password"))
                && !harmless(bare)
            {
                spans.push((from, from + bare.len()));
            } else if mysql
                && let Some(value) = bare.strip_prefix("-p")
                && !value.is_empty()
                && !harmless(value)
            {
                spans.push((from + 2, from + bare.len()));
            }
            last = word;
        }
    }
}
