//! Full Connect pipeline: relay + two devices + encrypted task roundtrip.
//! Uses the CLI binary with isolated HOME dirs so no real config is touched.

use std::process::{Command};
use std::time::Duration;

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_rally")
}

fn home(name: &str) -> String {
    let p = format!("/tmp/rally-pipeline-{name}");
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(format!("{p}/.config/rally")).unwrap();
    p
}

fn run(args: &[&str], home: &str) -> String {
    let out = Command::new(bin())
        .args(args)
        .env("HOME", home)
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).to_string()
}

#[test]
fn launch_runs_on_remote_device_and_streams_back() {
    let port = "17820";
    let relay_url = format!("http://127.0.0.1:{port}");
    let mut relay = Command::new(bin())
        .args(["relay", "--port", port])
        .spawn()
        .unwrap();
    std::thread::sleep(Duration::from_millis(500));

    let a = home("a");
    let b = home("b");
    run(&["connect", "setup", "--relay", &relay_url, "--name", "laptop"], &a);
    run(&["connect", "setup", "--relay", &relay_url, "--name", "server"], &b);

    let devices = run(&["connect", "devices"], &a);
    assert!(devices.contains("server"), "devices: {devices}");

    let mut serve = Command::new(bin())
        .args(["serve", "--relay", &relay_url])
        .env("HOME", &b)
        .spawn()
        .unwrap();
    std::thread::sleep(Duration::from_millis(700));

    let launched = run(
        &["connect", "launch", "server", "say only: PONG"],
        &a,
    );
    assert!(launched.contains("launched"), "launch: {launched}");

    std::thread::sleep(Duration::from_secs(18));
    let output = run(&["connect", "poll"], &a);
    assert!(output.contains("PONG"), "no streamed output: {output}");
    assert!(output.contains("done: true"), "task did not complete: {output}");

    let _ = serve.kill();
    let _ = relay.kill();
}
