//! Edge cases for what `redact` removes before a task record is kept (T49, edges): realistic
//! tool output, shapes the detectors were not written for, ordinary text that must survive, and
//! time on 4 MB of hostile input. Each test reports every case that failed, not only the first.
//! Every secret is made up and split with `concat!`, so no scanner takes this file for a leak.

use hived::redact::{REMOVED, redact};
use std::time::{Duration, Instant};

/// Each (text, secret): the secret must be gone, something removed, and a second pass a no-op.
fn leaks(cases: &[(String, &str)]) -> Vec<String> {
    let mut bad = vec![];
    for (text, secret) in cases {
        let (out, n) = redact(text);
        if out.contains(secret) || n == 0 || !out.contains(REMOVED) {
            bad.push(format!(
                "  input  {text:?}\n  secret {secret:?} kept, or nothing removed\n  output {out:?}"
            ));
        } else if redact(&out).0 != out {
            bad.push(format!(
                "  input {text:?}: not settled after one more pass: {out:?}"
            ));
        }
    }
    bad
}

/// Texts that must come back exactly as they were.
fn keeps(texts: &[&str]) -> Vec<String> {
    texts
        .iter()
        .filter_map(|t| {
            let (out, n) = redact(t);
            (out != *t || n != 0).then(|| format!("  input  {t:?}\n  output {out:?} ({n} removed)"))
        })
        .collect()
}

fn report(name: &str, bad: Vec<String>) {
    assert!(
        bad.is_empty(),
        "{name}: {} case(s) failed\n{}",
        bad.len(),
        bad.join("\n")
    );
}

// Made-up secrets, split so that the file holds no secret-shaped whole.
const NPM: &str = concat!("npmTok", "enAbC123xyz9");
const B64: &str = concat!("dXNlcjpz", "M2NyZXQ");
const KEY: &str = concat!("sk-proj-", "Qw3rTy9uIo1pAs5dFg7hJk");
const DB: &str = concat!("hunter", "2Xyz7Q");
const PG: &str = concat!("pg", "P4ssw0rdLong");
const ADO: &str = concat!("Adm1n", "Pw9z");
const JSONV: &str = concat!("tokV4l", "u3zz");
const BEARER: &str = concat!("abcDEF", "123ghi456");
const TOML: &str = concat!("tomlVal", "ue77");
const YAML: &str = concat!("yamlV", "al88");
const CRLF: &str = concat!("crlfPw", "d0rd");
const UNI: &str = concat!("p\u{e4}ss", "w\u{f6}rd");
const HOSTILE_END: &str = concat!("hostile", "End9Zq");
/// Long enough for every known shape's minimum tail.
const LONG: &str = concat!("abcDEF123ghi456", "JKLmno789pqr");

#[test]
fn tool_output_that_names_a_secret() {
    let cases: Vec<(String, &str)> = vec![
        (format!("//registry.npmjs.org/:_authToken={NPM}"), NPM),
        (format!("//registry.npmjs.org/:_password={B64}"), B64),
        (
            format!("E       AssertionError: assert {{'api_key': '{KEY}', 'ok': True}} == {{}}"),
            KEY,
        ),
        (format!("curl -u \"user:{DB}\" https://example.com"), DB),
        (format!("sshpass -p '{DB}' ssh host"), DB),
        (format!("PGPASSWORD={PG} psql -h db"), PG),
        (format!("MYSQL_PWD={PG} mysqldump app"), PG),
        (format!("OPENAI_API_KEY={KEY}"), KEY),
        (format!("Password = {ADO}"), ADO),
        (format!("connect(host='x', password='{PG}', port=5432)"), PG),
        (format!("let api_key = \"{KEY}\";"), KEY),
        (format!("PASSWORD={DB}\r\nNEXT=ok\r\n"), DB),
        (
            format!(
                "\u{1b}[1m\u{1b}[31merror\u{1b}[0m: Authorization: Bearer \u{1b}[32m{BEARER}\u{1b}[0m"
            ),
            BEARER,
        ),
        (format!("密码 password={DB}日本"), DB),
        (format!("éapi_token={JSONV}é"), JSONV),
        (format!("Authorization: Bearer {BEARER}ö"), BEARER),
        (format!("`password={PG}`"), PG),
        (
            format!("> Authorization: Bearer {BEARER}\n< Set-Cookie: sid={BEARER}; Path=/"),
            BEARER,
        ),
        (format!("> X-Hive-Token: {BEARER}"), BEARER),
        (
            format!("origin\thttps://ghp_{BEARER}@github.com/x/y (fetch)"),
            BEARER,
        ),
        (format!("export AWS_SECRET_ACCESS_KEY={KEY}"), KEY),
        (format!("?token={NPM}&secret={DB}"), NPM),
        (format!("?token={NPM}&secret={DB}"), DB),
    ];
    report("tool output", leaks(&cases));
}

#[test]
fn connection_strings_and_urls() {
    let cases: Vec<(String, &str)> = vec![
        (
            format!("postgres://app:{PG}@db:5432/app?sslmode=require"),
            PG,
        ),
        (format!("postgres://app:p@{PG}@db/app"), PG),
        (format!("postgres://user:pa/{PG}@host/db"), PG),
        (format!("mysql://root:{DB}@127.0.0.1/x"), DB),
        (format!("redis://:{DB}@cache:6379/0"), DB),
        (
            format!("mongodb+srv://u:{DB}@cluster0.abc.mongodb.net/db?retryWrites=true"),
            DB,
        ),
        (format!("amqp://guest:{DB}@rabbit:5672"), DB),
        (
            format!("git clone https://oauth2:{DB}@git.example.org/x/y.git"),
            DB,
        ),
        (
            format!(
                "Server=tcp:db.example.net,1433;Database=app;User ID=sa;Password={ADO};Encrypt=yes"
            ),
            ADO,
        ),
        (format!("Data Source=h;Initial Catalog=x;Pwd={ADO};"), ADO),
        (
            format!("jdbc:postgresql://h:5432/db?user=app&password={PG}&ssl=true"),
            PG,
        ),
        (
            format!("https://api.example.com/v1/x?api_key={KEY}&format=json"),
            KEY,
        ),
        (format!("https://example.com/cb?code={DB}&state=x"), DB),
        (format!("https://h/?access_token={JSONV}"), JSONV),
    ];
    report("connection strings", leaks(&cases));
}

#[test]
fn json_toml_and_yaml() {
    let cases: Vec<(String, &str)> = vec![
        (
            format!("{{\"body\": \"{{\\\"token\\\": \\\"{JSONV}\\\"}}\"}}"),
            JSONV,
        ),
        (
            format!("{{\"log\": \"{{\\\\\\\"api_key\\\\\\\": \\\\\\\"{KEY}\\\\\\\"}}\"}}"),
            KEY,
        ),
        (format!("{{\"token\":\"{JSONV}\"}}"), JSONV),
        (
            format!("{{\n  \"client_secret\":\n    \"{JSONV}\"\n}}"),
            JSONV,
        ),
        (format!("[db]\napi_key = \"{TOML}\"\n"), TOML),
        (format!("secret_key = '{TOML}'"), TOML),
        (format!("[auth]\ntoken = \"\"\"{TOML}\"\"\""), TOML),
        (format!("db:\n  password: {YAML}\n  host: x"), YAML),
        (format!("- token: {YAML}"), YAML),
        (format!("password: \"ab:{YAML}\""), YAML),
        (format!("api-key: {YAML}  # rotate monthly"), YAML),
    ];
    report("json, toml and yaml", leaks(&cases));
}

#[test]
fn windows_paths_crlf_and_invisible_characters() {
    let cases: Vec<(String, &str)> = vec![
        (format!("PASSWORD={CRLF}\r\nNEXT=ok"), CRLF),
        (format!("set PASSWORD={CRLF}\r\n"), CRLF),
        (
            format!(
                "-----BEGIN RSA PRIVATE KEY-----\r\n{B64}ab12Cd34Ef56\r\n-----END RSA PRIVATE KEY-----\r\n"
            ),
            "Cd34Ef56",
        ),
        (format!("pass\u{ad}word={DB}"), DB),
        (format!("pass\u{202e}word={DB}"), DB),
        (format!("pass\u{2066}word={DB}"), DB),
        (format!("pass\u{180e}word={DB}"), DB),
        (format!("{UNI}-password={DB}"), DB),
    ];
    report("crlf and invisible characters", leaks(&cases));
}

#[test]
fn known_token_shapes_and_private_keys() {
    let hex64 = "0123456789abcdef".repeat(4);
    let cases: Vec<(String, &str)> = vec![
        (format!("token sk-ant-api03-{LONG}"), LONG),
        (format!("github_pat_{LONG}"), LONG),
        (
            format!("AKIA{}", concat!("IOSFODNN", "7EXAMPLE")),
            "IOSFODNN7EXAMPLE",
        ),
        (format!("AIza{LONG}"), LONG),
        (format!("npm_{LONG}"), LONG),
        (format!("hf_{LONG}"), LONG),
        (format!("glpat-{LONG}"), LONG),
        (format!("xoxb-{LONG}"), LONG),
        (format!("SG.{LONG}.{DB}"), DB),
        (format!("sk_live_{LONG}"), LONG),
        (
            format!("https://hooks.slack.com/services/T0/B0/{LONG}"),
            LONG,
        ),
        (format!("dop_v1_{hex64}"), hex64.as_str()),
        (format!("eyJhbGciOiJIUzI1NiJ9.{LONG}.sig"), LONG),
        (
            format!(
                "-----BEGIN OPENSSH PRIVATE KEY-----\n{B64}AbCdEf\n-----END OPENSSH PRIVATE KEY-----"
            ),
            "AbCdEf",
        ),
        (format!("ya29.a0{LONG}"), LONG),
        (
            format!("https://discord.com/api/webhooks/123456789012345678/{LONG}"),
            LONG,
        ),
    ];
    report("token shapes", leaks(&cases));
}

#[test]
fn ordinary_output_survives() {
    report(
        "ordinary output",
        keeps(&[
            "error[E0308]: mismatched types\n  --> src/http.rs:12:5",
            "test result: ok. 12 passed; 0 failed; 0 ignored; finished in 0.31s",
            "   Compiling serde_json v1.0.140 (registry)",
            "PATH=/usr/local/bin:/usr/bin:/bin:/home/dev/.cargo/bin",
            "LANG=en_GB.UTF-8",
            "CLAUDE_CODE_SESSION_ID=3ce0af90-ce21-4475-98b6-787d4155d8f8",
            "HIVE_PORT=20000",
            "npm http fetch GET 200 https://registry.npmjs.org/left-pad 12ms (cache)",
            "https://example.com/docs/page?lang=en&sort=asc&page=2",
            "password_reset_flow.md is missing",
            "The password field is required.",
            "key: value",
            "max_tokens: 4000",
            "token_count=42",
            "C:\\Users\\dev\\AppData\\Local\\Temp\\claude\\s\\123456789012\\scratchpad",
            "C:\\Users\\dev\\.hive\\token",
            "===== 4 passed in 0.12s =====",
            "ssh -i ~/.ssh/id_ed25519_example dev@host",
            "git log --oneline -3\na360d90 expected schema 12",
            "cargo test --test task_records_redact_edges",
            "task T49 keep each task's brief",
            "let url = \"https://example.com/a\";",
            "docker compose up -d --build hived",
        ]),
    );
}

/// Names the detectors' weak rules catch although they are plain settings: they stay.
#[test]
fn settings_that_are_not_secrets_survive() {
    report(
        "settings",
        keeps(&[
            "PWD=/home/dev/hive",
            "SSH_AUTH_SOCK=/tmp/ssh-Abc123/agent.42",
        ]),
    );
}

/// A long name with upper case, lower case and a digit looks like a key: when unsure, it goes.
#[test]
fn a_long_mixed_identifier_is_removed() {
    let name = "SomeVeryLongTypeNameForTheRecordStoreModule2";
    assert_eq!(redact(name), (REMOVED.to_string(), 1));
}

/// Each hostile text gets a secret at its end, so a detector that gives up part-way shows up.
fn hostile(pieces: &[(&str, usize)]) -> String {
    let mut text = String::new();
    for (piece, times) in pieces {
        text.push_str(&piece.repeat(*times));
    }
    text.push_str(&format!("\npassword={HOSTILE_END}\n"));
    text
}

/// The awkward inputs, each a list of a piece and how often it comes.
fn awkward() -> Vec<(&'static str, Vec<(&'static str, usize)>)> {
    vec![
        ("named values", vec![("password=", 400_000)]),
        ("named values with braces", vec![("token: {", 500_000)]),
        ("headers", vec![("Authorization: ", 280_000)]),
        ("query values", vec![("?token=a", 500_000)]),
        ("url separators", vec![("://a@", 800_000), ("://", 300_000)]),
        (
            "key markers",
            vec![("-----BEGIN PRIVATE KEY-----\n", 150_000)],
        ),
        ("key ends", vec![("-----END PRIVATE KEY-----\n", 150_000)]),
        ("schemes", vec![("bearer ", 550_000)]),
        ("curl user", vec![("curl -u a:", 400_000)]),
        ("colour codes", vec![("\u{1b}[31m", 750_000)]),
        ("multibyte", vec![("é", 2_000_000)]),
        ("escaped newlines", vec![("\\n", 2_000_000)]),
        ("known prefixes", vec![("ghp_", 1_000_000)]),
        ("json web tokens", vec![("eyJ", 1_300_000)]),
        ("one line of base64", vec![("Aa1+", 1_000_000)]),
        ("one long hex run", vec![("0123456789abcdef", 250_000)]),
        ("quotes", vec![("x=\"", 1_300_000)]),
        ("one line, names", vec![("password ", 400_000)]),
        ("brackets", vec![("{[", 2_000_000)]),
        ("typed names", vec![("token:Vec<", 420_000)]),
        ("removed cookies", vec![("cookie=[removed]", 260_000)]),
        ("removed queries", vec![("?key=[removed]", 300_000)]),
        ("removed tags", vec![("<token>[removed]", 260_000)]),
        ("short names", vec![("pass(", 850_000)]),
        ("name pairs", vec![("\"name\":\"password\",", 230_000)]),
        ("value pairs", vec![("name:value:", 380_000)]),
        ("open calls", vec![("token=f(", 500_000)]),
        ("nested calls", vec![("token=(", 300_000), (")", 2_000_000)]),
        ("calls with a quote", vec![("token=f(\"", 420_000)]),
        ("triple quotes", vec![("x_token=\"\"\" ", 320_000)]),
        ("backslashes", vec![("token=\\", 540_000)]),
        ("one run of backslashes", vec![("\\", 4_000_000)]),
        ("sql addresses", vec![("a@tcp(", 700_000)]),
        ("yaml lists", vec![("secret:\n- a\n", 300_000)]),
        (
            "trailing marks",
            vec![("token:", 300_000), (";", 2_000_000)],
        ),
        ("typed generics", vec![("token: Vec<", 360_000)]),
        ("quoted cookies", vec![("cookie=\"a\",", 360_000)]),
        ("shell sums", vec![("pass=$((", 500_000)]),
        ("unclosed calls", vec![("token=f(\"x\" ", 380_000)]),
        ("a deep indent", vec![(" ", 2_000_000), ("key=1 ", 330_000)]),
        (
            "a deep indent, strong",
            vec![(" ", 2_000_000), ("token ", 330_000)],
        ),
        ("telling words", vec![("token x1y2z3w4 ", 270_000)]),
        ("commands that go on", vec![("curl -u \\\n", 400_000)]),
        (
            "terraform names",
            vec![("variable \"secret\" {\n", 190_000)],
        ),
        ("diff blocks", vec![("+password:\n", 380_000)]),
        ("tables", vec![("| token | ", 420_000)]),
        ("odd spaces", vec![("token:None,\u{a0}", 300_000)]),
        ("chained values", vec![("token=a||", 420_000), ("\"", 1)]),
        ("weak names in a row", vec![("key=", 1_000_000)]),
        ("weak names, dotted", vec![("a.secretid=", 360_000)]),
        ("names over blank lines", vec![("password:\n\n", 400_000)]),
        ("names over open quotes", vec![("password=(\n", 360_000)]),
        (
            "value fields",
            vec![("value:\n", 600_000), ("name: password\n", 1)],
        ),
        (
            "pairs over blocks",
            vec![("name: password\nvalue:\n  ", 200_000)],
        ),
        (
            "ordinary log lines",
            vec![("Compiling serde v1.0.140 (registry)\n", 110_000)],
        ),
    ]
}

/// Times `redact` on each awkward input, made a `part`th of its size, and checks that the
/// secret at its end is gone.
fn timed(part: usize, at_least: usize, limit: Duration) {
    // One timed test at a time, so that neither slows the other.
    static ALONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _alone = ALONE.lock().unwrap_or_else(|e| e.into_inner());
    let cases: Vec<(&str, Vec<(&str, usize)>)> = awkward()
        .into_iter()
        .map(|(name, pieces)| {
            let pieces = pieces.iter().map(|&(p, n)| (p, n.div_ceil(part))).collect();
            (name, pieces)
        })
        .collect();
    // A thread per input, but no more at once than a small machine has cores: a debug build
    // takes a second or more for each 4 MB, and each input is timed on its own.
    let at_once = std::thread::available_parallelism().map_or(2, |n| n.get().div_ceil(2));
    let mut results: Vec<(&str, Duration, bool)> = vec![];
    for some in cases.chunks(at_once) {
        results.extend(std::thread::scope(|scope| {
            let handles: Vec<_> = some
                .iter()
                .map(|(name, pieces)| {
                    scope.spawn(move || {
                        let text = hostile(pieces);
                        assert!(text.len() >= at_least, "{name}: {} bytes", text.len());
                        let started = Instant::now();
                        let (out, _) = redact(&text);
                        (*name, started.elapsed(), out.contains(HOSTILE_END))
                    })
                })
                .collect();
            handles
                .into_iter()
                .map(|h| h.join().unwrap())
                .collect::<Vec<_>>()
        }));
    }
    if std::env::var_os("HIVE_TEST_TIMES").is_some() {
        for (name, took, _) in &results {
            eprintln!("{took:?} {name}");
        }
    }
    let slow: Vec<String> = results
        .iter()
        .filter(|(_, took, _)| *took > limit)
        .map(|(name, took, _)| format!("  {name}: {took:?}"))
        .collect();
    let kept: Vec<String> = results
        .iter()
        .filter(|(_, _, kept)| *kept)
        .map(|(name, _, _)| format!("  {name}: the secret at the end was kept"))
        .collect();
    assert!(slow.is_empty(), "slow:\n{}", slow.join("\n"));
    assert!(kept.is_empty(), "{}", kept.join("\n"));
}

#[test]
fn four_megabytes_of_hostile_input_is_quick() {
    timed(1, 3_500_000, Duration::from_secs(8));
}

#[test]
fn a_megabyte_of_each_awkward_input_is_quick() {
    timed(4, 850_000, Duration::from_secs(3));
}

/// Names that say `pass` or `pw` rather than `password`: common in env files and CLI flags.
#[test]
fn short_password_names_are_removed() {
    let cases: Vec<(String, &str)> = vec![
        (format!("DB_PASS={DB}"), DB),
        (format!("SMTP_PASS={PG}"), PG),
        (format!("sshpass --pass {DB} host"), DB),
        (format!("DB_PW={PG}"), PG),
    ];
    report("short password names", leaks(&cases));
}
