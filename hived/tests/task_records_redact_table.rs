//! Passwords full of the characters that confuse a parser, in the formats a record is likely
//! to hold (T49). No part of any password may be left. Every password is made up.

use hived::redact::redact;

/// What each password is made of. None of these may be found afterwards, and none stands in
/// any format's own text.
const PIECES: [&str; 4] = ["zqVx", "Mk81", "pLw7", "rTy5"];

/// The marks stand for the four pieces.
const SHAPES: [&str; 16] = [
    "1(2",
    "1)2(3)",
    "1{2}[3",
    "1}2]3",
    "1\"2\"3",
    "1'2 3",
    "1,2;3",
    "1 2 # 3",
    "1`2\\3",
    "\"1(2\"",
    "1\");2",
    "1#2=3&4",
    "(1) 2",
    "[1]=2",
    "{1: 2, 3}",
    "1 || 2 + 3",
];

fn password(shape: &str) -> String {
    shape
        .chars()
        .map(|c| match c {
            '1'..='4' => PIECES[c as usize - '1' as usize].to_string(),
            c => c.to_string(),
        })
        .collect()
}

/// A double-quoted string, as JSON, TOML, YAML, Rust, Python, JavaScript and C# escape it.
fn double(p: &str) -> String {
    format!("\"{}\"", p.replace('\\', "\\\\").replace('"', "\\\""))
}

/// A single-quoted string, escaped with backslashes: Python and JavaScript.
fn single(p: &str) -> String {
    format!("'{}'", p.replace('\\', "\\\\").replace('\'', "\\'"))
}

/// The text of each format holding `p`, for those that can hold it.
fn formats(p: &str) -> Vec<(&'static str, String)> {
    let dq = double(p);
    let sq = single(p);
    // YAML and SQL double a quote; a shell closes the string around it.
    let doubled = format!("'{}'", p.replace('\'', "''"));
    let shell = format!("'{}'", p.replace('\'', "'\\''"));
    let shell_dq = format!(
        "\"{}\"",
        p.replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('`', "\\`")
    );
    let ado = format!("\"{}\"", p.replace('"', "\"\""));
    let mut all = vec![
        ("shell", format!("DB_PASSWORD={shell}")),
        ("shell export", format!("export DB_PASSWORD={shell_dq}")),
        (".env quoted", format!("DB_PASSWORD={dq}")),
        ("JSON", format!("{{\"password\": {dq}, \"port\": 5432}}")),
        (
            "JSON nested",
            format!("  \"db\": {{\"clientSecret\":{dq}}}"),
        ),
        ("YAML double", format!("db:\n  password: {dq}")),
        ("YAML single", format!("db:\n  password: {doubled}")),
        (
            "YAML block",
            format!("db:\n  password: |\n    {p}\n  port: 1"),
        ),
        ("YAML next line", format!("db:\n  password:\n    {dq}")),
        ("TOML basic", format!("password = {dq}")),
        ("TOML triple", format!("password = \"\"\"\n{p}\"\"\"")),
        ("Rust", format!("let password = {dq};")),
        (
            "Rust typed",
            format!("let password: String = String::from({dq});"),
        ),
        (
            "Rust env",
            format!("let token = env::var(\"X\").unwrap_or({dq}.into());"),
        ),
        ("Python", format!("password = {sq}")),
        (
            "Python default",
            format!("password = os.environ.get(\"X\", {dq})"),
        ),
        ("Python wrapped", format!("password = (\n    {dq}\n)")),
        (
            "Python typed",
            format!("def f(password: Optional[str] = {sq}):"),
        ),
        ("JavaScript", format!("const password = {sq};")),
        (
            "JavaScript new",
            format!("const password = new SecretString({dq});"),
        ),
        (
            "JavaScript object",
            format!("connect({{ user: 'a', password: {sq} }})"),
        ),
        ("C#", format!("var password = {dq};")),
        ("C# verbatim", format!("var password = @{ado};")),
        ("C", format!("char password[] = {dq};")),
        ("Go", format!("var password string = {dq}")),
        ("SQL", format!("CREATE USER a IDENTIFIED BY {doubled};")),
        ("SQL set", format!("SET PASSWORD = {doubled};")),
        (
            "connection string",
            format!("Server=db;Password={ado};Encrypt=true"),
        ),
        ("flag", format!("tool --password {shell} --port 1")),
        ("flag joined", format!("tool --password={shell_dq} run")),
        (
            "curl",
            format!(
                "curl -u {} https://example.com",
                shell.replacen('\'', "'user:", 1)
            ),
        ),
        ("mysql", format!("mysql -p{shell} app")),
        ("sshpass", format!("sshpass -p {shell} ssh host")),
        (
            "header",
            format!(
                "curl -H \"Authorization: Bearer {}\" url",
                &shell_dq[1..shell_dq.len() - 1]
            ),
        ),
        (
            "pair",
            format!("{{\"name\":\"DB_PASSWORD\",\"value\":{dq}}}"),
        ),
        (
            "pair reversed",
            format!("{{\"value\":{dq},\"name\":\"DB_PASSWORD\"}}"),
        ),
        (
            "key pair",
            format!("{{\"key\":\"DB_PASSWORD\",\"value\":{dq}}}"),
        ),
        (
            "key pair reversed",
            format!("{{\"value\":{dq},\"key\":\"DB_PASSWORD\"}}"),
        ),
        (
            "pair over lines",
            format!("- name: DB_PASSWORD\n  value: {dq}"),
        ),
    ];
    // Unquoted, where the format can hold it so.
    if !p.starts_with(['"', '\'', '{', '[', '(', '`']) {
        all.push((".env bare", format!("DB_PASSWORD={p}")));
        all.push(("Windows set", format!("set DB_PASSWORD={p}")));
        if !p.contains(" #") && !p.contains(": ") {
            all.push(("YAML plain", format!("password: {p}")));
        }
    }
    if !p.contains('\'') {
        all.push(("TOML literal", format!("password = '{p}'")));
    }
    if !p.contains("\"#") {
        all.push(("Rust raw", format!("let password = r#\"{p}\"#;")));
    }
    // (a) After a line that a `\\` wraps.
    all.extend([
        ("wrapped shell", format!("DB_PASSWORD=\\\n{shell}")),
        (
            "wrapped flag",
            format!("tool --password \\\n  {shell} --port 1"),
        ),
        (
            "wrapped curl",
            format!(
                "curl -s \\\n  -u {} \\\n  https://example.com",
                shell.replacen('\'', "'user:", 1)
            ),
        ),
        (
            "wrapped mysql",
            format!("mysql -h db \\\n  -u root -p{shell} app"),
        ),
        (
            "wrapped sshpass",
            format!("sshpass \\\n  -p {shell} ssh host"),
        ),
        (
            "wrapped header",
            format!(
                "curl \\\n  -H \"Authorization: Bearer {}\" url",
                &shell_dq[1..shell_dq.len() - 1]
            ),
        ),
    ]);
    // (b) As what stands in when a variable is empty.
    all.extend([
        (
            "shell default",
            format!(
                "PGPASS=\"${{DB_PASSWORD:-{}}}\"",
                &shell_dq[1..shell_dq.len() - 1]
            ),
        ),
        (
            "JavaScript or",
            format!("connect(process.env.DB_PASSWORD || {sq})"),
        ),
        (
            "JavaScript nullish",
            format!("const db = process.env.DB_PASSWORD ?? {dq};"),
        ),
        ("JavaScript assign", format!("opts.password ||= {dq}")),
        (
            "JavaScript nullish assign",
            format!("opts.password ??= {sq}"),
        ),
        (
            "Python or",
            format!("connect(os.getenv(\"DB_PASSWORD\") or {sq})"),
        ),
        (
            "Python getenv",
            format!("connect(os.getenv(\"DB_PASSWORD\", {dq}))"),
        ),
        (
            "Rust unwrap_or",
            format!("connect(env::var(\"DB_PASSWORD\").unwrap_or({dq}.into()))"),
        ),
        (
            "C# nullish",
            format!("Open(Environment.GetEnvironmentVariable(\"DB_PASSWORD\") ?? {dq});"),
        ),
    ]);
    // (c) A name and a value with no `=` or `:`.
    all.extend([
        ("Dockerfile ENV", format!("ENV DB_PASSWORD {p}")),
        ("setx", format!("setx DB_PASSWORD {p}")),
        ("fish set", format!("set -x API_TOKEN {p}")),
        ("redis config", format!("requirepass {p}")),
        (
            "aws configure",
            format!("aws configure set aws_secret_access_key {p}"),
        ),
        ("markdown table", format!("| DB_PASSWORD | {p} |")),
        ("markdown bold", format!("**Password** {p}")),
    ]);
    all
}

#[test]
fn no_part_of_a_password_is_left() {
    let (mut total, mut failed) = (0, vec![]);
    for shape in SHAPES {
        let p = password(shape);
        for (format, text) in formats(&p) {
            let text = format!("Connecting to the database\n{text}\ndone in 3s");
            let (out, _) = redact(&text);
            total += 1;
            let left = PIECES.iter().any(|piece| out.contains(piece));
            if left || redact(&out) != (out.clone(), 0) || !out.starts_with("Connecting") {
                failed.push(format!("  {format} with {p:?}: {out:?}"));
            }
        }
    }
    if std::env::var_os("HIVE_TEST_TIMES").is_some() {
        eprintln!("{total} combinations");
    }
    assert!(
        failed.is_empty(),
        "{} of {total}:\n{}",
        failed.len(),
        failed.join("\n")
    );
}

/// The examples of the second review.
#[test]
fn the_reviews_examples_leave_nothing() {
    let (a, b) = (PIECES[0], PIECES[1]);
    let cases = [
        format!("DB_PASSWORD={a}(9\nNAME=\"app\"\nPORT=80"),
        format!("DB_PASSWORD={a}(9\nit's up\nPORT=80"),
        format!("DB_PASSWORD={a}(9)x \"{b}\""),
        format!("password={a}(\"{b}\")"),
        format!("let token = env::var(\"TOKEN\").unwrap_or(\"{a}\".into());"),
        format!("password = os.getenv(\"DB_PASSWORD\") or \"{a}\""),
        format!("const password = new SecretString(\"{a}\")"),
        format!("const token = await fetchToken(\"{a}\")"),
        format!("let password: Zeroizing<String> = Zeroizing::new(\"{a}\")"),
        format!("def f(password: Optional[str] = \"{a}\")"),
        format!("char password[] = \"{a}\";"),
        format!("var password string = \"{a}\""),
        format!("{{\"key\":\"DB_PASSWORD\",\"value\":\"{a}\"}}"),
        format!("{{\"value\":\"{a}\",\"key\":\"DB_PASSWORD\"}}"),
        format!("const token = process.env.API_TOKEN ??\n    \"{a}\";"),
        format!("let token = env::var(\"TOKEN\")\n    .unwrap_or_else(|_| \"{a}\".into());"),
    ];
    let failed: Vec<String> = cases
        .iter()
        .filter_map(|text| {
            let (out, _) = redact(text);
            let left = out.contains(a) || out.contains(b);
            (left || redact(&out) != (out.clone(), 0)).then(|| format!("  {text:?}: {out:?}"))
        })
        .collect();
    assert!(failed.is_empty(), "{}", failed.join("\n"));
    // What stands on later lines stays.
    assert!(redact(&cases[0]).0.ends_with("\nNAME=\"app\"\nPORT=80"));
}
