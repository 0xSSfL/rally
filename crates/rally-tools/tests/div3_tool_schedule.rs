//! Division 3 harvest: exercises `src/tool_schedule.rs` before its one-line
//! `pub mod tool_schedule;` wiring lands in `lib.rs` (owned by another
//! division this round). Including it here also runs its unit tests.

#[path = "../src/tool_schedule.rs"]
mod tool_schedule;

use tool_schedule::{plan, Call, Mode};

/// End-to-end shape of a realistic model batch: explore in parallel, then a
/// same-file edit/read pair that must not race, then verify via shell.
#[test]
fn realistic_batch_waves() {
    let batch = vec![
        Call::new("grep", vec!["src".into()]),
        Call::new("read", vec!["src/main.rs".into()]),
        Call::new("read", vec!["src/lib.rs".into()]),
        Call::new("edit", vec!["src/main.rs".into()]),
        Call::new("read", vec!["src/main.rs".into()]),
        Call::new("bash", vec![]),
    ];
    // Legacy (default): everything at once, including the racing pair.
    assert_eq!(plan(&batch, Mode::Legacy, 0).waves, vec![vec![0, 1, 2, 3, 4, 5]]);
    // Barriers: reads together; edit waits for the read of the same file;
    // re-read waits for the edit; shell alone last. Width stays 3.
    let p = plan(&batch, Mode::Barriers, 0);
    assert_eq!(p.waves, vec![vec![0, 1, 2], vec![3], vec![4], vec![5]]);
    assert_eq!(p.max_width(), 3);
    assert_eq!(p.conflicts_serialized, 2);
}

/// Micro-benchmark (ignored by default):
/// `cargo test -p rally-tools --test div3_tool_schedule -- --ignored --nocapture`
/// Planner overhead must stay negligible next to one tool spawn (~µs) and
/// utterly negligible next to a model turn it can save (~seconds + tokens).
#[test]
#[ignore = "micro-benchmark; run with --ignored --nocapture"]
fn bench_plan_32_calls() {
    let batch: Vec<Call> = (0..32)
        .map(|i| {
            let name = ["read", "grep", "edit", "read"][i % 4];
            Call::new(name, vec![format!("src/mod{}.rs", i % 8)])
        })
        .collect();
    let iters = 20_000;
    // Warm up + keep the result observable.
    let mut waves = 0usize;
    for _ in 0..1_000 {
        waves += plan(&batch, Mode::Barriers, 0).waves.len();
    }
    let start = std::time::Instant::now();
    for _ in 0..iters {
        waves += std::hint::black_box(plan(&batch, Mode::Barriers, 0)).waves.len();
    }
    let elapsed = start.elapsed();
    println!(
        "tool_schedule::plan 32 calls: {:?}/plan over {iters} iters (waves checksum {waves})",
        elapsed / iters
    );
    // Generous ceiling: catches accidental quadratic blowups, not CI noise.
    assert!(elapsed / iters < std::time::Duration::from_millis(1));
}
