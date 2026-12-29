//! Benchmark for CLI argv secret redaction (OpenCode v2.7.0 principle,
//! 2026-12-29: redact secret flag values from CLI logs).
//! Fixtures are fake secrets; counts how many survive verbatim in the
//! logged argv, plus redaction throughput.
//!   cargo run -p rally-util --example redact_argv_bench
use std::time::Instant;

fn redact(argv: &[String]) -> Vec<String> {
    rally_util::redact::redact_argv(argv)
}

fn main() {
    let fixtures: Vec<(Vec<String>, &str)> = vec![
        (vec!["run".into(), "--api-key".into(), "sk-fakefakefake123".into()], "sk-fakefakefake123"),
        (vec!["run".into(), "--token=ghp_fakefakefake123".into()], "ghp_fakefakefake123"),
        (vec!["serve".into(), "--password".into(), "hunter2hunter2".into()], "hunter2hunter2"),
        (vec!["run".into(), "https://user:p4ssw0rdValue@host.example/x".into()], "p4ssw0rdValue"),
        (vec!["run".into(), "Authorization: Bearer abcdef1234567890SECRET".into()], "abcdef1234567890SECRET"),
        (vec!["run".into(), "--secret-key".into(), "whatever123456".into()], "whatever123456"),
        (vec!["run".into(), "--session-token=whatever123456".into()], "whatever123456"),
        (vec!["run".into(), "https://h/x?api_key=querysecret123".into()], "querysecret123"),
        (vec!["run".into(), "API_KEY=envsecret123".into()], "envsecret123"),
        (vec!["run".into(), "sk_live_fakefakefake123".into()], "sk_live_fakefakefake123"),
        (vec!["run".into(), "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxIn0.signaturepart".into()], "eyJhbGciOiJIUzI1NiJ9"),
        (vec!["run".into(), "--model".into(), "deepseek/deepseek-v4".into(), "fix the bug".into(), "task-20261229".into()], "deepseek/deepseek-v4"),
    ];
    let mut leaks = 0;
    for (argv, secret) in &fixtures[..fixtures.len()-1] {
        if redact(argv).iter().any(|a| a.contains(secret)) {
            leaks += 1;
        }
    }
    let benign = redact(&fixtures[fixtures.len()-1].0);
    println!("secret leaks in logged argv: {leaks}/{}", fixtures.len()-1);
    println!("benign argv unchanged: {}", benign == fixtures[fixtures.len()-1].0);
    let argv = fixtures[0].0.clone();
    let iterations = 100_000;
    let start = Instant::now();
    for _ in 0..iterations {
        std::hint::black_box(redact(&argv));
    }
    println!(
        "redact cost: {:.2} us/call",
        start.elapsed().as_secs_f64() * 1e6 / iterations as f64
    );
}
