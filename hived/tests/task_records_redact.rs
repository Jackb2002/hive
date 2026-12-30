//! What is removed from a record before it is kept (T49), and what must stay. Every
//! secret-shaped string here is made up and put together with `concat!`, so no scanner takes
//! this file for a leak.

use hived::redact::{REMOVED, redact};

/// Each text holds `SECRET` parts that must be gone.
fn gone(text: &str, secret: &str) {
    let (out, n) = redact(text);
    assert!(
        !out.contains(secret),
        "kept `{secret}` of {text:?}: {out:?}"
    );
    assert!(n >= 1 && out.contains(REMOVED), "{text:?} -> {out:?} ({n})");
    assert_eq!(redact(&out), (out.clone(), 0), "not idempotent: {text:?}");
}

fn kept(text: &str) {
    assert_eq!(redact(text), (text.to_string(), 0), "changed {text:?}");
}

const KEY_LINE: &str = concat!(
    "MIIEowIBAAKCAQEA0Zq3",
    "Xb9aTqkLmNoPqRsTuVwXyZ0123456789abcdEFGHijklMN"
);

#[test]
fn private_key_blocks() {
    for label in ["", "RSA ", "OPENSSH ", "EC ", "ENCRYPTED "] {
        let block = format!(
            "-----BEGIN {label}PRIVATE KEY-----\n{KEY_LINE}\nq1w2E3r4=\n-----END {label}PRIVATE KEY-----"
        );
        let text = format!("before\n{block}\nafter");
        let (out, _) = redact(&text);
        assert_eq!(out, format!("before\n{REMOVED}\nafter"), "{label}");
        gone(&block, "q1w2E3r4");
    }
    let pgp =
        "-----BEGIN PGP PRIVATE KEY BLOCK-----\n\nlQOYBF0abc\n-----END PGP PRIVATE KEY BLOCK-----";
    gone(pgp, "lQOYBF0abc");
    // Cut off after the start: all that follows goes.
    let (out, _) = redact("ok\n-----BEGIN PRIVATE KEY-----\nabcDEF12\nshort9");
    assert_eq!(out, format!("ok\n{REMOVED}"));
    // Cut off before the end: the lines of the key before it.
    let (out, _) = redact("the log says\nabcDEF12ghi\nQ2w=\n-----END PRIVATE KEY-----\nthen more");
    assert_eq!(out, format!("the log says\n{REMOVED}\nthen more"));
    // One line with written `\n`, as in JSON.
    let json = r#"{"k":"-----BEGIN PRIVATE KEY-----\nabcDEF12ghi\n-----END PRIVATE KEY-----\n"}"#;
    gone(json, "abcDEF12ghi");
    let tail = r#"{"k":"abcDEF12ghi\nZz9=\n-----END PRIVATE KEY-----\n"}"#;
    gone(tail, "abcDEF12ghi");
    gone(tail, "Zz9=");
    // A long line of a key's body by itself.
    gone(&format!("  {KEY_LINE}"), KEY_LINE);
    gone(&format!("+{KEY_LINE}"), KEY_LINE);
}

#[test]
fn headers_in_every_form() {
    let secret = concat!("s3cr", "etValue99");
    for text in [
        format!("Authorization: Bearer {secret}"),
        format!("authorization: token {secret}"),
        format!("Proxy-Authorization: Digest username=\"a\", response=\"{secret}\""),
        format!("curl -H \"Authorization: ApiKey {secret}\" http://x"),
        format!("curl -H 'X-Hive-Token: {secret}' http://x"),
        format!("{{\"Authorization\": \"Basic {secret}\"}}"),
        format!("{{\\\"x-api-key\\\": \\\"{secret}\\\"}}"),
        format!("headers.insert(\"X-Api-Key\", \"{secret}\")"),
        format!("Cookie: theme=dark; session={secret}"),
        format!("Set-Cookie: sid=\"{secret}\"; Path=/"),
        format!("x-hive-token={secret}"),
        format!("GET / HTTP/1.1\\r\\nX-Hive-Token: {secret}\\r\\nHost: x"),
    ] {
        gone(&text, secret);
    }
}

#[test]
fn bearer_and_basic_anywhere() {
    gone(
        concat!("it sent Bearer abc123", "def456ghi and failed"),
        "abc123def456ghi",
    );
    gone(concat!("Basic dXNlcjpw", "YXNzd29yZA=="), "dXNlcjpw");
    kept("Bearer authentication is used; a basic understanding of Basic Authentication.");
}

#[test]
fn keys_and_values() {
    let secret = concat!("hunter", "2Xyz");
    for text in [
        format!("PASSWORD={secret}"),
        format!("export API_TOKEN={secret}"),
        format!("DB_PASSWD='{secret} with spaces'"),
        format!("  password: {secret} and more words"),
        format!("client_secret: \"{secret}\""),
        format!("\"apiKey\": \"{secret}\","),
        format!("{{\\\"accessKey\\\": \\\"{secret}\\\"}}"),
        format!("run --password {secret} now"),
        format!("run --token={secret} now"),
        format!("run --api-key '{secret}'"),
        format!("config => [ secret => '{secret}' ]"),
        format!("let privateKey = \"{secret}\";"),
        format!("AWS_SECRET_ACCESS_KEY={secret}"),
        format!("STRIPE_KEY={secret}"),
        format!("passphrase: {secret}"),
        format!("credentials = {secret}"),
        format!("auth_key={secret}"),
        format!("the api key: {secret}"),
        format!("env[\"APP_PWD\"] = \"{secret}\""),
        format!("<password>{secret}</password>"),
        format!("\\nGITHUB_TOKEN={secret}\\n"),
        format!("password: |\n  {secret}\n  second\nnext: 1"),
        format!("\"credentials\": {{\n  \"user\": \"{secret}\"\n}}"),
        format!("curl -u admin:{secret} http://x"),
        format!("sshpass -p {secret} ssh host"),
        format!("machine h login me password {secret}"),
        format!("password=ab\"{secret}"),
        format!("password=ab)cd;{secret}"),
        format!("\"token\":\n    \"{secret}\""),
        format!("let token = Some(\"{secret}\");"),
        format!("password: String::from(\"{secret}\")"),
    ] {
        gone(&text, secret);
    }
    gone("password=123456", "123456");
}

#[test]
fn urls_and_query_parameters() {
    for (text, secret) in [
        ("postgres://app:pa55word@db.example.test:5432/x", "pa55word"),
        (
            "https://someTokenHere@example.test/repo.git",
            "someTokenHere",
        ),
        ("redis://:p@ss/w#rd?x@cache.example.test/0", "w#rd"),
        ("https://u:ab/cd@example.test", "ab/cd"),
        ("https://example.test/a?key=abc12345&page=2", "abc12345"),
        ("https://example.test/a?x=1&sig=ZZtop9", "ZZtop9"),
        ("https://example.test/cb?code=4f9a1c&state=x", "4f9a1c"),
        ("https://example.test/a?access_token=qqq111", "qqq111"),
        ("https://example.test/a?signature=deadbeef1", "deadbeef1"),
    ] {
        gone(text, secret);
    }
    let (out, _) = redact("https://example.test/a?key=abc12345&page=2");
    assert!(out.ends_with("&page=2"), "{out}");
    kept("see http://localhost:7473/a/@scope/pkg and https://example.test/@user");
}

#[test]
fn tokens_known_by_their_shape() {
    for secret in [
        concat!("ghp_", "0123456789abcdefgh"),
        concat!("gho_", "0123456789abcdefgh"),
        concat!("ghu_", "0123456789abcdefgh"),
        concat!("ghs_", "0123456789abcdefgh"),
        concat!("ghr_", "0123456789abcdefgh"),
        concat!("github_pat_", "11AAAAAAA0123456789_abc"),
        concat!("glpat-", "0123456789abcdef"),
        concat!("AKIA", "IOSFODNN7EXAMPLE"),
        concat!("ASIA", "IOSFODNN7EXAMPLE"),
        concat!("sk-ant-", "api03-abcdefgh"),
        concat!("sk-", "proj0123456789abcdefgh"),
        concat!("xoxb-", "1111-2222-abcdef"),
        concat!("xoxp-", "1111-2222-abcdef"),
        concat!("xapp-", "1-A111-222-abc"),
        concat!(
            "https://hooks.slack.com/",
            "services/T000/B000/XXXXXXXXXXXX"
        ),
        concat!("npm_", "0123456789abcdefghij0123"),
        concat!("pypi-", "AgEIcHlwaS5vcmcCJDAw"),
        concat!("AIza", "SyA-0123456789abcdefghij"),
        concat!("eyJhbGciOiJIUzI1NiJ9", ".eyJzdWIiOiIxIn0.abcDEF123"),
        concat!("hf_", "abcdefghijklmnopqrstuvwx"),
        concat!("tskey-", "auth-k123456CNTRL-abcdef"),
        concat!("SG.", "abcdefgh12345678.ijklmnop"),
        concat!("rk_live_", "0123456789abc"),
        concat!("sk_live_", "0123456789abc"),
        // hive's own token shape.
        concat!(
            "0123456789abcdef0123456789abcdef",
            "0123456789abcdef0123456789abcdef"
        ),
        // Mixed and long.
        concat!("Zx8qLm2Nv7Bc4Kj1Hg", "5Fd9Sa3Po6Iu0Yt"),
        concat!("wJalrXUtnFEMI+K7MDENG", "bPxRfiCYEXAMPLEKEY12"),
    ] {
        gone(secret, secret);
        gone(&format!("it printed \"{secret}\" there"), secret);
        gone(&format!("line\\n{secret}"), secret);
    }
    gone(
        concat!("key_ghp_", "0123456789abcdefgh"),
        "0123456789abcdefgh",
    );
}

#[test]
fn colour_codes_and_control_characters_hide_nothing() {
    gone(
        concat!("ghp\u{1b}[31m", "_0123456789\u{1b}[0mabcdefgh"),
        "abcdefgh",
    );
    gone("pass\u{0}word=hun\u{200b}ter2", "hunter2");
    gone(
        "\u{1b}[1mTOKEN\u{1b}[0m=\u{1b}[32mabc123\u{1b}[0m",
        "abc123",
    );
    assert_eq!(
        redact("\u{1b}[1;32mok\u{1b}[0m\r\n\tdone\u{7}").0,
        "ok\n\tdone"
    );
}

#[test]
fn ordinary_text_and_code_stay() {
    for text in [
        "the token is checked before the route runs",
        "Passwords and tokens are removed on hived's side.",
        "a missing or wrong token gets 401",
        "pub struct Guard { pub token: String, }",
        "    token: Option<String>,",
        "fn check(token: &str) -> bool {",
        "let n = TOKEN_HEADER.len(); use crate::token::Token;",
        "max_tokens: 4000",
        "`X-Hive-Token` header (the token is in ~/.hive/token)",
        "error[E0308]: mismatched types\n  --> src/http.rs:12:5",
        "commit 8b569a3f0c1d2e3f4a5b6c7d8e9f0a1b2c3d4e5f",
        "id 3ce0af90-ce21-4475-98b6-787d4155d8f8",
        "test a_very_long_test_name_that_goes_on_and_on_for_a_while ... ok",
        "Compiling hived v0.1.0 (/src/hive/hived)",
        "the risk-level of this task-list is low",
        "Authorization is checked first.",
        "password=$PASSWORD",
        "--------\n========\n",
        "",
    ] {
        kept(text);
    }
}

#[test]
fn any_text_is_safe_and_quick() {
    let mut odd = String::new();
    for piece in [
        "é",
        "😀",
        "\\",
        "\"",
        "'",
        "{",
        "[",
        "=",
        ":",
        "@",
        "://",
        "?",
        "&",
        "-----",
        "BEGIN ",
        "END ",
        "PRIVATE KEY",
        "password",
        "token",
        "Bearer ",
        "eyJ",
        "sk-",
        "\n",
        " ",
        "\u{1b}",
        "[removed]",
        "<",
        ">",
        "|",
        "\\n",
        "(",
        ")",
        "\"\"\"",
        "\\\\\\\"",
        "name",
        "value: ",
        "Some(",
        "@tcp(",
        "pass",
        "PWD=/",
        "&str = ",
        "- ",
    ] {
        odd.push_str(piece);
    }
    // Every pair of pieces next to each other, in a fixed order: no panic, and settled.
    let chars: Vec<char> = odd.chars().collect();
    let mut seed = 7u64;
    for _ in 0..3000 {
        let mut text = String::new();
        for _ in 0..12 {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            let at = (seed >> 33) as usize % chars.len();
            let len = 1 + (seed >> 17) as usize % 9;
            text.extend(chars[at..].iter().take(len));
        }
        let (once, _) = redact(&text);
        assert_eq!(redact(&once).0, once, "{text:?}");
    }
    // One huge line with something to look at on every few bytes.
    let started = std::time::Instant::now();
    for piece in [
        "token: String, ",
        "password=",
        "a://",
        "{\"secret\": ",
        "?key=",
        "eyJ",
        "cookie,",
        "----END PRIVATE KEY",
    ] {
        redact(&piece.repeat(1_000_000 / piece.len()));
    }
    assert!(started.elapsed().as_secs() < 60, "{:?}", started.elapsed());
}

// ---------- the shapes found by the first review ----------

/// Each (text, secret): every one that leaks is reported, not only the first.
fn all_gone(cases: &[(String, &str)]) {
    let bad: Vec<String> = cases
        .iter()
        .filter_map(|(text, secret)| {
            let (out, n) = redact(text);
            let settled = redact(&out) == (out.clone(), 0);
            (out.contains(secret) || n == 0 || !settled)
                .then(|| format!("  {text:?} -> {out:?} (settled: {settled})"))
        })
        .collect();
    assert!(bad.is_empty(), "{} failed:\n{}", bad.len(), bad.join("\n"));
}

fn all_kept(texts: &[&str]) {
    let bad: Vec<String> = texts
        .iter()
        .filter_map(|t| {
            let (out, n) = redact(t);
            (out != *t || n != 0).then(|| format!("  {t:?} -> {out:?}"))
        })
        .collect();
    assert!(bad.is_empty(), "{} changed:\n{}", bad.len(), bad.join("\n"));
}

const PW: &str = concat!("zq", "Vx81mK");
const WORDY: &str = concat!("zq Vx81", "mK wq");

#[test]
fn short_names_of_a_password() {
    all_gone(&[
        (format!("DB_PASS={PW}"), PW),
        (format!("--pass {PW}"), PW),
        (format!("auth: {{ user: 'a', pass: '{PW}' }}"), PW),
        (format!("DB_PW={PW}"), PW),
        (format!("passcode: {PW}"), PW),
        (format!("JWT={PW}"), PW),
        (format!("SENTRY_DSN={PW}"), PW),
        (format!("otp = {PW}"), PW),
        (format!("  pass: {PW}"), PW),
        ("otp: 493817".to_string(), "493817"),
        ("DB_PASS=4938".to_string(), "4938"),
    ]);
    all_kept(&[
        "pass: 12",
        "{\"pass\": 12, \"fail\": 0}",
        "12 passed; 0 failed",
        "PASS: a failing gate still blocks",
        "PASS: the report is kept",
        "bypass: enabled-for-everyone",
        "passes: Several99",
        "Tests: 12 passed, 12 total",
        "tests/test_auth.py::test_login PASSED",
        "pass=0; fail=0; skipped=0",
        "ok()  { pass=$((pass+1)); echo done; }",
        "result: ok ? \"pass\" : \"fail\"",
        "**A pass:** run one at the end of every turn",
    ]);
}

#[test]
fn a_value_after_a_type() {
    all_gone(&[
        (format!("const API_KEY: &str = \"{PW}\";"), PW),
        (format!("let password: &str = \"{PW}\""), PW),
        (format!("password: string = \"{PW}\""), PW),
        (format!("private apiKey: string = '{PW}'"), PW),
        (format!("token: Option<&str> = Some(\"{PW}\")"), PW),
        (format!("const TOKEN: &'static str = \"{PW}\";"), PW),
        (format!("password?: string | null = \"{PW}\""), PW),
    ]);
    all_kept(&[
        "    token: Option<String>,",
        "fn check(token: &str) -> bool {",
        "let token: Option<String> = None;",
        "token: &'static str,",
    ]);
}

#[test]
fn a_value_in_brackets_after_a_strong_name() {
    all_gone(&[
        (format!("token = Some(\n    \"{PW}\",\n)"), PW),
        (format!("password: Some(\"{WORDY}\")"), "Vx81"),
        (format!("secret = String::from(\"{WORDY}\");"), "Vx81"),
        (format!("password = (\n  \"{PW}\"\n)"), PW),
        (format!("token = make(\")\", \"{PW}\")"), PW),
    ]);
    // An unclosed bracket takes no more than its cap: what is far below stays.
    for open in ["{", "[", "Some("] {
        let text = format!(
            "token: {open}\n\"a\"\n{}the end of the log",
            "a line\n".repeat(5000)
        );
        let (out, _) = redact(&text);
        assert!(out.ends_with("the end of the log"), "{open}");
    }
}

#[test]
fn pairs_headers_escapes_and_quotes() {
    all_gone(&[
        (
            format!("{{\"name\": \"DB_PASSWORD\", \"value\": \"{PW}\"}}"),
            PW,
        ),
        (
            format!("{{\"value\": \"{PW}\", \"name\": \"DB_PASSWORD\"}}"),
            PW,
        ),
        (
            format!("{{\n  \"name\": \"DB_PASSWORD\",\n  \"value\": \"{PW}\"\n}}"),
            PW,
        ),
        (
            format!("{{\n  \"value\": \"{PW}\",\n  \"name\": \"API_TOKEN\"\n}}"),
            PW,
        ),
        (
            format!("env:\n  - name: DB_PASSWORD\n    value: {PW}\n"),
            PW,
        ),
        (format!("  - value: {PW}\n    name: DB_PASSWORD\n"), PW),
        (format!("(b'X-Api-Key', b'{PW}')"), PW),
        (format!("[\n  'X-Api-Key',\n  '{PW}'\n]"), PW),
        (format!("[\n  \"Authorization\",\n  \"{PW}\"\n]"), PW),
        (
            format!("{{\\\\\\\"password\\\\\\\":\\\\\\\"{PW}\\\\\\\"}}"),
            PW,
        ),
        (
            format!(
                "{{\\\\\\\\\\\\\\\"password\\\\\\\\\\\\\\\":\\\\\\\\\\\\\\\"{PW}\\\\\\\\\\\\\\\"}}"
            ),
            PW,
        ),
        (format!("token = \"\"\"{PW}\"\"\""), PW),
        (format!("password = '''{PW}'''"), PW),
        (format!("password = \"\"\"\n{PW}\n\"\"\""), PW),
        (format!("password: |+\n  {PW}\n"), PW),
        (format!("password: >+\n  {PW}\n"), PW),
        (format!("password: |2-\n  {PW}\n"), PW),
        (format!("passwords:\n  - {PW}\n  - other\nnext: 1"), PW),
        (format!("api_keys:\n- {PW}\n"), PW),
        (format!("DB_PASSWORD      {PW}"), PW),
    ]);
    all_kept(&[
        "{\"name\": \"HOME\", \"value\": \"/home/dev\"}",
        "- name: LOG_LEVEL\n  value: debug",
        "TOKEN_HEADER  is read once",
    ]);
}

#[test]
fn command_lines_and_addresses() {
    let token = concat!("abcDEF123ghi", "456JKL");
    all_gone(&[
        (format!("app:{PW}@tcp(db:3306)/app"), PW),
        (format!("curl -uadmin:{PW} http://x"), PW),
        (format!("curl --user=admin:{PW} http://x"), PW),
        (format!("mysql -uroot -p{PW} app"), PW),
        (format!("mariadb-dump -p{PW} app"), PW),
        (format!("machine h\n  login me\n  password {PW}\n"), PW),
        (format!("got ya29.a0{token}"), token),
        (
            format!("https://discord.com/api/webhooks/123456789/{token}"),
            token,
        ),
        (
            format!("https://discordapp.com/api/webhooks/123456789/{token}"),
            token,
        ),
        ("https://u:1234/5@host.example/x".to_string(), "1234"),
    ]);
    all_kept(&[
        "mkdir -p /tmp/x",
        "ssh -p2222 dev@host",
        "see http://localhost:7473/a/@scope/pkg",
        "http://registry.example.test:4873/@scope/pkg",
    ]);
}

#[test]
fn invisible_characters_split_nothing() {
    let cases: Vec<(String, &str)> = [
        '\u{ad}',
        '\u{180e}',
        '\u{200b}',
        '\u{200e}',
        '\u{202a}',
        '\u{202e}',
        '\u{2060}',
        '\u{2064}',
        '\u{2066}',
        '\u{2069}',
        '\u{feff}',
        '\u{fe00}',
        '\u{fe0f}',
        '\u{e0001}',
    ]
    .into_iter()
    .map(|c| (format!("pass{c}word={PW}"), PW))
    .collect();
    all_gone(&cases);
}

#[test]
fn a_file_name_with_a_line_number_stays_whole() {
    all_kept(&[
        "  --> src/token.rs:12:5",
        "    at Object.<anonymous> (/x/token.test.js:12:5)",
        "test_token.py:45: AssertionError: expected 1",
        "C:\\x\\token.rs:12:5",
        "src/password.ts:7",
    ]);
    all_gone(&[
        (format!("token.rs: {PW}"), PW),
        (format!("api.token:{PW}"), PW),
    ]);
}

#[test]
fn a_working_folder_is_no_password() {
    all_kept(&[
        "PWD=/home/dev/hive",
        "OLDPWD=/tmp",
        "PWD=C:\\Users\\dev\\hive",
        "PWD=C:/Users/dev/hive",
        "SSH_AUTH_SOCK=/tmp/ssh-Abc123/agent.42",
    ]);
    all_gone(&[
        (format!("PWD={PW}"), PW),
        (format!("Pwd={PW};"), PW),
        (format!("DB_PASSWORD=/{PW}"), PW),
    ]);
}
