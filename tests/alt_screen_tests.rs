//! Regression: the TUI must not leave stale host-terminal content visible.

use std::io::Read;
use std::num::NonZeroU16;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use portable_pty::{native_pty_system, CommandBuilder, PtySize};
use vt100::Parser;

const MARKER: &str = "STALE-SHELL-CONTENT-MUST-DISAPPEAR";

#[test]
fn tui_uses_alternate_screen_and_clears_stale_content() {
    let size = PtySize {
        rows: 24,
        cols: 100,
        pixel_width: 0,
        pixel_height: 0,
    };
    let pair = native_pty_system().openpty(size).unwrap();

    let home = PathBuf::from("/tmp/rally-alt-screen-test");
    let cfg = home.join(".config").join("rally");
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&cfg).unwrap();
    std::fs::write(cfg.join("rally.json"), r#"{"version":1,"sessions":[]}"#).unwrap();

    let parser = Arc::new(Mutex::new(Parser::new(
        NonZeroU16::new(24).unwrap(),
        NonZeroU16::new(100).unwrap(),
        0,
    )));
    // Simulate stale host-terminal output already on screen.
    parser
        .lock()
        .unwrap()
        .process(format!("{MARKER}\r\n").as_bytes());
    assert!(parser.lock().unwrap().screen().contents().contains(MARKER));
    let p = Arc::clone(&parser);
    let reader = pair.master.try_clone_reader().unwrap();
    std::thread::spawn(move || {
        let mut reader = reader;
        let mut buf = [0u8; 4096];
        while let Ok(n) = reader.read(&mut buf) {
            if n == 0 {
                break;
            }
            p.lock().unwrap().process(&buf[..n]);
        }
    });

    let mut cmd = CommandBuilder::new(env!("CARGO_BIN_EXE_rally"));
    cmd.env("HOME", &home);
    let mut child = pair.slave.spawn_command(cmd).unwrap();

    // Wait until the alternate screen is active instead of a fixed sleep.
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    while !parser.lock().unwrap().screen().alternate_screen() {
        assert!(std::time::Instant::now() < deadline, "TUI did not enter the alternate screen");
        std::thread::sleep(Duration::from_millis(20));
    }
    let screen = parser.lock().unwrap().screen().contents();
    assert!(
        !screen.contains(MARKER),
        "stale shell content still visible:\n{screen}"
    );

    let _ = child.kill();
}
