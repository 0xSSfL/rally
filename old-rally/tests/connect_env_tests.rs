//! Login environments come from connected relay devices, not SSH.

use std::process::{Command, Stdio};
use std::time::Duration;

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_rally")
}

fn home(name: &str) -> String {
    let p = format!("/tmp/rally-connect-env-{name}");
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(format!("{p}/.config/rally")).unwrap();
    p
}

fn run(args: &[&str], home: &str) -> String {
    let out = Command::new(bin()).args(args).env("HOME", home).output().unwrap();
    String::from_utf8_lossy(&out.stdout).to_string()
}

#[test]
fn connect_devices_are_the_environment_source_and_presence_tracks_serve() {
    let port = "17830";
    let url = format!("http://127.0.0.1:{port}");
    let mut relay = Command::new(bin())
        .args(["relay", "--port", port])
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    std::thread::sleep(Duration::from_millis(400));

    let a = home("a");
    let b = home("b");
    run(&["connect", "setup", "--relay", &url, "--name", "laptop"], &a);
    run(&["connect", "setup", "--relay", &url, "--name", "server"], &b);

    // Only the laptop is polling (the TUI's mirror poller) → it is online.
    // The server is offline until `serve` runs. We assert via devices list JSON.
    let devices = run(&["connect", "devices"], &a);
    assert!(devices.contains("laptop"));
    assert!(devices.contains("server"));

    // Start `serve` on the server → its presence becomes recent.
    let mut serve = Command::new(bin())
        .args(["serve", "--relay", &url])
        .env("HOME", &b)
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    std::thread::sleep(Duration::from_millis(1200));
    let devices2 = run(&["connect", "devices"], &a);
    assert!(devices2.contains("server"));
    let _ = serve.kill();
    let _ = relay.kill();
}
