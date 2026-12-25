//! Micro-benchmark for opt-in tool-output compression (Division 6).
//! Run: cargo run -p rally-tools --example tool_compression_bench -- [repo-root]
//! Synthetic cases + real repo outputs (grep scan for `pub fn`, largest .rs
//! file read twice, a real `grep -rn` stdout as bash output). Tokens = bytes/4 estimate.

use std::path::{Path, PathBuf};
use std::time::Instant;

use rally_tools::tool_compression::{
    CompressionConfig, GrepMatch, ReadDedupe, estimate_tokens, hashline_format, summarize_bash, summarize_grep,
};
use rally_tools::tools::grep::{DisplayMatch, to_model_content};

fn row(name: &str, before: usize, after: usize, micros: u128) {
    let saved = 100.0 * (1.0 - after as f64 / before.max(1) as f64);
    println!(
        "{name:<44} {before:>9} B ({:>6} tok) -> {after:>8} B ({:>5} tok)  saved {saved:5.1}%  ({micros} us/op)",
        estimate_tokens(before),
        estimate_tokens(after)
    );
}

fn timed<T>(iters: u32, f: impl Fn() -> T) -> (T, u128) {
    let start = Instant::now();
    let mut out = None;
    for _ in 0..iters {
        out = Some(f());
    }
    (out.unwrap(), start.elapsed().as_micros() / u128::from(iters))
}

fn collect_rs(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        let p = e.path();
        if p.is_dir() && p.file_name().is_some_and(|n| n != "target" && n != ".git") {
            collect_rs(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

fn main() {
    let cfg = CompressionConfig::enabled();
    let root = std::env::args().nth(1).unwrap_or_else(|| ".".into());
    println!("== synthetic ==");

    // Grep: 500 matches / 50 files. Current = first-100 verbatim.
    let matches: Vec<GrepMatch> = (0..50)
        .flat_map(|f| {
            (0..10).map(move |i| GrepMatch {
                path: format!("/repo/crates/pkg{f}/src/module.rs"),
                line: i * 37 + 3,
                text: format!("    pub fn handler_{i}(&self, ctx: &Context) -> Result<Output> {{"),
            })
        })
        .collect();
    let display: Vec<DisplayMatch> = matches
        .iter()
        .take(100)
        .map(|m| DisplayMatch { path: m.path.clone(), line: m.line, text: m.text.clone() })
        .collect();
    let (summary, us) = timed(200, || summarize_grep(&matches, true, &cfg).unwrap());
    row("grep synthetic 500 matches (vs first-100)", to_model_content(&display, true).len(), summary.len(), us);

    // Bash: 3500-line build log with errors. Current = 50 KiB tail capture.
    let mut log = String::from("$ cargo test --workspace\n");
    for i in 0..3000 {
        log.push_str(&format!("   Compiling crate-{i} v0.1.0 (/repo/crates/crate-{i})\n"));
    }
    log.push_str("error[E0308]: mismatched types\nwarning: unused variable `x`\n");
    for i in 0..500 {
        log.push_str(&format!("test suite_{i} ... ok\n"));
    }
    log.push_str("error: test failed, to rerun pass `-p rally-tools`\n");
    let tail = &log[log.len().saturating_sub(50 * 1024)..];
    let (summary, us) = timed(200, || summarize_bash(&log, &cfg, Some("saved to /data/tool_x")).unwrap());
    row("bash synthetic build log (vs 50KiB tail)", tail.len(), summary.len(), us);

    // Read dedupe: same 30 KiB page read twice. Current = full twice.
    let page = "fn example() { /* code */ }\n".repeat(1000);
    let (stub, us) = timed(200, || {
        let mut d = ReadDedupe::new();
        let _ = d.check("k", &page, &cfg);
        d.check("k", &page, &cfg).unwrap()
    });
    row("read synthetic repeat page (2nd read)", page.len(), stub.len(), us);

    // Hashline: overhead on read vs anchor-only edit reference.
    let formatted = hashline_format(&page, 1);
    row("hashline read overhead (1000 lines)", page.len(), formatted.len(), 0);
    let old_block = page.lines().take(20).collect::<Vec<_>>().join("\n");
    println!(
        "{:<44} {:>9} B oldString block -> {} B anchor (edit payload, excl. new text)",
        "hashline edit reference (20-line block)",
        old_block.len(),
        "123#a3f9c1".len()
    );

    println!("\n== real repo outputs ({root}) ==");
    let mut files = Vec::new();
    collect_rs(&Path::new(&root).join("crates"), &mut files);
    files.sort();

    // Real grep: every `pub fn` line under crates/ (capped scan, exact count printed).
    let mut real: Vec<GrepMatch> = Vec::new();
    let mut largest: (usize, PathBuf, String) = (0, PathBuf::new(), String::new());
    for f in &files {
        let Ok(text) = std::fs::read_to_string(f) else { continue };
        if text.len() > largest.0 {
            largest = (text.len(), f.clone(), text.clone());
        }
        for (i, line) in text.lines().enumerate() {
            if line.contains("pub fn ") {
                real.push(GrepMatch { path: f.display().to_string(), line: i as u64 + 1, text: line.to_string() });
            }
        }
    }
    println!("scanned {} .rs files, {} `pub fn` matches", files.len(), real.len());
    let first100: Vec<DisplayMatch> = real
        .iter()
        .take(100)
        .map(|m| DisplayMatch { path: m.path.clone(), line: m.line, text: m.text.clone() })
        .collect();
    let (summary, us) = timed(50, || summarize_grep(&real[..real.len().min(100)], true, &cfg).unwrap());
    row("grep real `pub fn` first-100 set", to_model_content(&first100, true).len(), summary.len(), us);

    // Real read: largest file, first page (50 KiB cap) read twice.
    let page: String = largest.2.chars().take(50 * 1024).collect();
    println!("largest file: {} ({} B)", largest.1.display(), largest.0);
    let (stub, us) = timed(50, || {
        let mut d = ReadDedupe::new();
        let _ = d.check("k", &page, &cfg);
        d.check("k", &page, &cfg).unwrap()
    });
    row("read real largest-file page (2nd read)", page.len(), stub.len(), us);
    let formatted = hashline_format(&page, 1);
    row("hashline overhead on that page", page.len(), formatted.len(), 0);

    // Real bash: a real command's stdout (`grep -rn "pub fn" crates`).
    if let Ok(out) = std::process::Command::new("grep").args(["-rn", "pub fn", "crates"]).current_dir(&root).output() {
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        println!("real command output: {} B, {} lines", text.len(), text.lines().count());
        if text.len() > cfg.bash_max_bytes {
            // Current shell capture would return only the last 50 KiB.
            let tail = &text[text.len() - 50 * 1024..];
            let (summary, us) = timed(50, || summarize_bash(tail, &cfg, Some("saved to /data/tool_x")).unwrap());
            row("bash real grep stdout (vs 50KiB tail)", tail.len(), summary.len(), us);
        }
    }
}
