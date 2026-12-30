//! Removes passwords, keys and tokens from text before hived keeps it
//! (docs/components/handover.md#task-records). Hand-written, linear in the text's length.
//! It errs towards removing: a record with a gap is better than one with a secret.
//!
//! Each detector marks byte ranges to remove; they are merged and replaced by [`REMOVED`].

/// What stands where something was removed.
pub const REMOVED: &str = "[removed]";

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
            '\u{200b}'..='\u{200f}' | '\u{2060}' | '\u{feff}' => {}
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

/// The quote opening at `i`: its length and character. `\"` counts, as in JSON in a string.
fn quote_at(b: &[u8], i: usize) -> Option<(usize, u8)> {
    match b.get(i)? {
        c @ (b'"' | b'\'' | b'`') => Some((1, *c)),
        b'\\' => match b.get(i + 1)? {
            c @ (b'"' | b'\'') => Some((2, *c)),
            _ => None,
        },
        _ => None,
    }
}

/// The inside of a quoted value opened at `i`: up to the matching quote, else to `eol`.
fn quoted(b: &[u8], i: usize, eol: usize) -> Option<(usize, usize)> {
    let (len, q) = quote_at(b, i)?;
    let start = i + len;
    let mut j = start;
    while j < eol {
        if len == 2 {
            if b[j] == b'\\' && b.get(j + 1) == Some(&q) {
                return Some((start, j));
            }
        } else if b[j] == b'\\' {
            j += 2;
            continue;
        } else if b[j] == q {
            return Some((start, j));
        }
        j += 1;
    }
    Some((start, eol))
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
                    j += 1;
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
            } else if comma {
                continue;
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
    if STRONG.iter().any(|w| flat.contains(w)) {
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

fn weak_looks_secret(value: &str) -> bool {
    value.len() >= 8 && !value.bytes().all(|c| c.is_ascii_lowercase())
}

/// The closing bracket matching the one at `open`, else the end of the text.
fn closing(b: &[u8], open: usize) -> usize {
    let (o, c) = if b[open] == b'{' {
        (b'{', b'}')
    } else {
        (b'[', b']')
    };
    let mut depth = 0usize;
    for (i, &x) in b.iter().enumerate().skip(open) {
        if x == o {
            depth += 1;
        } else if x == c {
            depth -= 1;
            if depth == 0 {
                return i;
            }
        }
    }
    b.len()
}

/// `KEY=value`, `key: value`, `"key": "value"`, `--token value`, `<password>x</password>`.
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
        let mut k = z;
        let closed = quote_at(b, k);
        k += closed.map_or(0, |q| q.0);
        if b.get(k) == Some(&b']') {
            k += 1;
        }
        let blank = skip_blanks(b, k);
        let spaced = blank > k;
        k = blank;
        let rest = &b[k..];
        let colon;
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
            (k, colon) = (k + 1, rest[0] == b':');
        } else if rest.starts_with(b",")
            && closed.is_some()
            && quote_at(b, skip_blanks(b, k + 1)).is_some()
        {
            (k, colon) = (k + 1, false);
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
        } else {
            continue;
        }
        k = skip_blanks(b, k);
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
        // A YAML block: the more indented lines below.
        if colon && matches!(s[k..line].trim(), "|" | ">" | "|-" | ">-") {
            let indent = |at: usize| skip_blanks(b, at) - at;
            let own = indent(line_start);
            let mut end = line;
            while end < b.len() {
                let next = end + 1;
                let to = s[next..].find('\n').map_or(b.len(), |n| next + n);
                if !s[next..to].trim().is_empty() && indent(next) <= own {
                    break;
                }
                end = to;
            }
            if end > line {
                spans.push((line + 1, end));
                covered = end;
            }
            continue;
        }
        if let Some((from, to)) = quoted(b, k, line) {
            let value = &s[from..to];
            let secret = !(value.is_empty()
                || value == REMOVED
                || is_variable(value)
                || counted(&words, value));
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
        // Unquoted. At the start of a line the value is the rest of it, spaces and all.
        let lead = &s[line_start..a];
        let starts_line = lead.len() <= 60
            && lead
                .trim_start_matches(|c: char| c.is_whitespace() || "-+>\"'$".contains(c))
                .trim_start_matches("export ")
                .trim_start_matches("set ")
                .trim_start_matches("env:")
                .is_empty();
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
        let code = first == value || first.ends_with([',', ';', ')', '{']);
        let value = value.trim_end_matches([',', ';', ')', '}', ']']);
        if value.is_empty() || (code && harmless(first)) || counted(&words, value) {
            continue;
        }
        if kind == Named::Strong || weak_looks_secret(value) {
            spans.push((k, k + value.len()));
            covered = k + value.len();
        }
    }
}

// ---------- URLs ----------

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
            // Odd characters in a password, not a port followed by a path with an `@`.
            Some(slash) => user[..slash]
                .iter()
                .position(|&c| c == b':')
                .is_some_and(|c| !user[c + 1..slash].iter().all(u8::is_ascii_digit)),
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
    const SHAPES: [(&str, bool, usize, Class); 29] = [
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

/// `curl -u user:password`, `sshpass -p password`, and a netrc's `password x`.
fn command_lines(s: &str, spans: &mut Spans) {
    let mut at = 0;
    for line in s.split('\n') {
        let start = at;
        at += line.len() + 1;
        let curl = line.contains("curl");
        let sshpass = line.contains("sshpass");
        let netrc = line.contains("login ") && line.contains("password ");
        if !(curl || sshpass || netrc) {
            continue;
        }
        let mut last = "";
        let mut off = start;
        for word in line.split(' ') {
            let here = off;
            off += word.len() + 1;
            if word.is_empty() {
                continue;
            }
            let bare = word.trim_matches(['"', '\'', '`']);
            let from = here + word.find(bare).unwrap_or(0);
            if curl && matches!(last, "-u" | "--user" | "-U" | "--proxy-user") {
                if let Some(c) = bare.find(':')
                    && !harmless(&bare[c + 1..])
                {
                    spans.push((from + c + 1, from + bare.len()));
                }
            } else if ((sshpass && last == "-p") || (netrc && last == "password"))
                && !harmless(bare)
            {
                spans.push((from, from + bare.len()));
            }
            last = word;
        }
    }
}
