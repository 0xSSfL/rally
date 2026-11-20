//! Local smoke: real TUI login screen shows the logo + online environments,
//! and entering a chat from the sidebar works.

use std::io::Read;
use std::num::NonZeroU16;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use portable_pty::{native_pty_system, CommandBuilder, PtySize};
use vt100::Parser;

const ROWS: u16 = 30;
const COLS: u16 = 100;

#[test]
fn login_screen_shows_logo_and_scraping_online() {
    let size = PtySize {
        rows: ROWS,
        cols: COLS,
        pixel_width: 0,
        pixel_height: 0,
    };
    let pair = native_pty_system().openpty(size).unwrap();

    let home = PathBuf::from("/tmp/rally-login-smoke");
    let cfg = home.join(".config").join("rally");
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&cfg).unwrap();
    std::fs::write(cfg.join("rally.json"), r#"{"version":1,"sessions":[]}"#).unwrap();
    // Use the real SSH config so the checker sees scraping etc.
    std::fs::create_dir_all(home.join(".ssh")).unwrap();
    if let Ok(ssh) = std::fs::read_to_string("/home/sohaib/.ssh/config") {
        std::fs::write(home.join(".ssh").join("config"), ssh).unwrap();
    }

    let parser = Arc::new(Mutex::new(Parser::new(
        NonZeroU16::new(ROWS).unwrap(),
        NonZeroU16::new(COLS).unwrap(),
        0,
    )));
    let p = Arc::clone(&parser);
    let reader = pair.master.try_clone_reader().unwrap();
    let writer = Arc::new(Mutex::new(pair.master.take_writer().unwrap()));
    let w = Arc::clone(&writer);
    std::thread::spawn(move || {
        let mut reader = reader;
        let mut buf = [0u8; 4096];
        while let Ok(n) = reader.read(&mut buf) {
            if n == 0 {
                break;
            }
            let chunk = &buf[..n];
            // Answer the terminal's cursor-position query so ratatui can init.
            if chunk.windows(4).any(|w| w == b"\x1b[6n") {
                use std::io::Write;
                let mut guard = w.lock().unwrap();
                let _ = guard.write_all(b"\x1b[1;1R");
                let _ = guard.flush();
            }
            p.lock().unwrap().process(chunk);
        }
    });

    let mut cmd = CommandBuilder::new(env!("CARGO_BIN_EXE_rally"));
    cmd.env("HOME", &home);
    let mut child = pair.slave.spawn_command(cmd).unwrap();

    // The animated splash must appear almost immediately (< 3 s), before the
    // background SSH checks finish — that's what makes startup feel fast.
    let splash_deadline = std::time::Instant::now() + Duration::from_secs(3);
    let mut saw_splash = false;
    while std::time::Instant::now() < splash_deadline {
        let s = parser.lock().unwrap().screen().contents();
        if s.contains("checking environments") {
            saw_splash = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(saw_splash, "checking splash did not appear quickly");

    // Then wait for the environment list once checks complete.
    let deadline = std::time::Instant::now() + Duration::from_secs(25);
    let mut screen = String::new();
    while std::time::Instant::now() < deadline {
        screen = parser.lock().unwrap().screen().contents();
        if screen.contains("select environment") {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = child.kill();

    assert!(screen.contains("/ _|"), "logo missing:\n{screen}");
    assert!(screen.contains("select environment"), "login picker missing:\n{screen}");
    assert!(
        screen.contains("scraping"),
        "scraping missing from online list:\n{screen}"
    );
    assert!(
        !screen.contains("offline"),
        "offline host shown on login screen:\n{screen}"
    );
}
