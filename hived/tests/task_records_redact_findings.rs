//! The findings of the third review of `redact` (T49), one test each, named for the finding.
//! Every secret is made up and put together with `concat!`.

use hived::redact::redact;
use std::time::{Duration, Instant};

const S: &str = concat!("Hunt", "er2xyz");

/// Each text holds `S`: no part of it may be left, and a second pass changes nothing.
fn gone(cases: &[String]) {
    let bad: Vec<String> = cases
        .iter()
        .filter_map(|text| {
            let (out, _) = redact(text);
            let left = out.contains(&S[..6]) || out.contains(&S[4..]);
            (left || redact(&out) != (out.clone(), 0)).then(|| format!("  {text:?} -> {out:?}"))
        })
        .collect();
    assert!(bad.is_empty(), "{} failed:\n{}", bad.len(), bad.join("\n"));
}

/// The secret's line may lose its rest, but each of `stays` is still there.
fn stays(text: &str, stays: &[&str]) {
    let (out, _) = redact(text);
    let lost: Vec<&&str> = stays.iter().filter(|s| !out.contains(**s)).collect();
    assert!(lost.is_empty(), "lost {lost:?} of {text:?}:\n{out:?}");
}

fn kept(texts: &[&str]) {
    let bad: Vec<String> = texts
        .iter()
        .filter_map(|t| {
            let (out, _) = redact(t);
            (out != *t).then(|| format!("  {t:?} -> {out:?}"))
        })
        .collect();
    assert!(bad.is_empty(), "{} changed:\n{}", bad.len(), bad.join("\n"));
}

#[test]
fn high_1_wrapped_commands() {
    gone(&[
        format!("curl -s \\\n  -u bob:{S} \\\n  https://example.com"),
        format!("curl -s \\\n  --user bob:{S} \\\n  https://example.com"),
        format!("mysql -h db \\\n  -u root -p{S} app"),
        format!("curl.exe -s `\n  -u bob:{S} `\n  https://example.com"),
        format!("curl -s ^\n  -u bob:{S} ^\n  https://example.com"),
    ]);
}

#[test]
fn high_2_fallbacks_with_no_name_on_the_left() {
    gone(&[
        format!("connect(process.env.DB_PASSWORD || \"{S}\")"),
        format!("const db = process.env.DB_PASSWORD ?? \"{S}\";"),
        format!("connect(env::var(\"DB_PASSWORD\").unwrap_or(\"{S}\".into()))"),
        format!("opts.password ||= \"{S}\""),
        format!("opts.password ??= \"{S}\""),
    ]);
}

/// Many spaces and then many names on one line: the indent is measured once.
#[test]
fn medium_1_a_long_indent_costs_nothing_more() {
    let took = |size: usize| {
        let text = format!("{}{}", " ".repeat(size / 2), "key=1 ".repeat(size / 12));
        let started = Instant::now();
        redact(&text);
        started.elapsed()
    };
    let (small, large) = (took(100_000), took(200_000));
    if std::env::var_os("HIVE_TEST_TIMES").is_some() {
        eprintln!("indent: 100 KB {small:?}, 200 KB {large:?}");
    }
    assert!(large < Duration::from_secs(1), "{small:?}, then {large:?}");
}

#[test]
fn medium_2_a_function_body_stays() {
    stays(
        "fn login(password: &str, user: &str) -> Result<Session> {\n    let row = find(user)?;\n    Ok(row)\n}\ntest result: ok",
        &["    let row = find(user)?;\n    Ok(row)\n}\ntest result: ok"],
    );
}

#[test]
fn medium_3_compiler_lines_and_diffs_stay() {
    let after = [
        "error: aborting due to 1 previous error",
        "test result: FAILED. 3 passed; 1 failed",
    ];
    stays(
        &format!(
            "12 |     let token = fetch(\n   |                 ^^^^^ not found\n\n{}\n{}",
            after[0], after[1]
        ),
        &["^^^^^ not found", after[0], after[1]],
    );
    stays(
        &format!(
            "+    let token = fetch(\n+        url,\n     let other = 1;\n{}",
            after[1]
        ),
        &["url,", "let other = 1;", after[1]],
    );
}

#[test]
fn medium_4_a_lifetime_is_no_open_quote() {
    stays(
        "struct A<'a> {\n    token: Cow<'a, str>,\n    name: &'a str,\n    size: usize,\n}",
        &["    name: &'a str,\n    size: usize,\n}"],
    );
}

#[test]
fn medium_5_blocks_inside_a_diff_or_a_listing() {
    gone(&[
        format!("+  password: |\n+    {S}\n+  port: 1"),
        format!("-  password: |\n-    {S}\n   port: 1"),
        format!("+password: |\n+  {S}"),
        format!("12 |   password: |\n13 |     {S}\n14 |   port: 1"),
        format!("    12 | password = \"\"\"\n    13 | {S}\n    14 | \"\"\""),
    ]);
    stays(
        &format!("+  password: |\n+    {S}\n+  port: 1"),
        &["port: 1"],
    );
}

#[test]
fn medium_6_no_separator_after_the_name() {
    gone(&[
        format!("**Password**: {S}"),
        format!("ENV DB_PASSWORD {S}"),
        format!("setx DB_PASSWORD {S}"),
        format!("set -x API_TOKEN {S}"),
        format!("requirepass {S}"),
        format!("npm config set //registry.example.com/:_authToken {S}"),
        format!("aws configure set aws_secret_access_key {S}"),
        format!("| DB_PASSWORD | {S} |"),
        format!("user.setPassword(\"{S}\")"),
        format!("client.password(\"{S}\")"),
        format!("client.basic_auth(\"bob\", Some(\"{S}\"))"),
        format!("assert_eq!(password, \"{S}\")"),
        format!("variable \"db_password\" {{\n  type    = string\n  default = \"{S}\"\n}}"),
        format!("<password type=\"string\">{S}</password>"),
        format!("<key>password</key>\n\t<string>{S}</string>"),
        format!("CREATE USER a IDENTIFIED WITH mysql_native_password BY '{S}';"),
        format!("INSERT INTO users (name, password) VALUES ('bob', '{S}');"),
    ]);
    kept(&[
        "The password field is required.",
        "remove passwords, keys and tokens before saving",
        "Each task's token is checked, and `secret` names are listed in the docs.",
        "The token is base64, or a sha256 of it; see docs/components/handover.md.",
        "   Compiling tokenizers v0.19.1",
        "test token_store::reads_it_back ... ok (123.45ms)",
        "    println!(\"Enter your password\");",
        "let t = env::var(\"TOKEN\")?;",
    ]);
}

#[test]
fn medium_7_unknown_names_and_flags() {
    gone(&[
        format!("dbpass={S}"),
        format!("smtppass: {S}"),
        format!("creds = {S}"),
        format!("WIFI_PSK={S}"),
        format!("docker login -u bob -p {S} registry.example.com"),
        format!("redis-cli -h db -a {S} ping"),
        format!("openssl enc -d -aes-256-cbc -k {S} -in a.bin"),
        format!("gh secret set DEPLOY_X --body {S}"),
        format!("$s = ConvertTo-SecureString \"{S}\" -AsPlainText -Force"),
        format!("args: [\"-u\", \"bob:{S}\"]"),
        format!("run(['curl', '--user', 'bob:{S}'])"),
    ]);
}

#[test]
fn low_1_counts_of_tests_and_tokens_stay() {
    kept(&[
        "Pass: 12 | Fail: 1",
        "pass: 5/5",
        "pass: 98%",
        "Tokens: 12,345 in",
        "Tokens: 12,345 in, 678 out",
    ]);
}

#[test]
fn low_2_an_unexpected_token_message_stays() {
    kept(&["SyntaxError: Unexpected token '<', \"<!DOCTYPE \"... is not valid JSON"]);
}

#[test]
fn low_3_other_punctuation_round_a_name() {
    gone(&[
        format!("password\u{ff1a} {S}"),
        format!("\u{201c}password\u{201d}: \u{201c}{S}\u{201d}"),
        format!("&quot;password&quot;: &quot;{S}&quot;"),
    ]);
}

#[test]
fn low_4_a_key_that_starts_with_a_slash() {
    gone(&[format!("STORAGE_KEY=/k3Jb{S}")]);
}

#[test]
fn low_5_two_token_shapes_with_no_name() {
    gone(&[
        format!("AGE-SECRET-KEY-1{}", "QPZRY9X8GF2TVDW0S3JN54KHCE6MUA7L"),
        format!("the app used shpat_{S}{S} and failed"),
    ]);
    let (out, _) = redact(concat!(
        "AGE-SECRET-",
        "KEY-1QPZRY9X8GF2TVDW0S3JN54KHCE6MUA7L"
    ));
    assert!(!out.contains("QPZRY9"), "{out}");
}
