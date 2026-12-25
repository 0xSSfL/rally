//! Rally Connect end to end: relay registration, device listing, presence, and
//! relay devices as the login environment source (PR #26's feature).
//!
//! These run the real binary (`rally relay`, `rally connect ...`) against
//! isolated XDG folders, so they exercise the CLI surface for real. No GitHub
//! or network access is needed: the tests pin the device account with
//! `RALLY_CONNECT_ACCOUNT` instead of reading `gh`.

mod common;

use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use common::Env;

/// The account every test machine signs in as (both ends of a test share it,
/// which is the point: the relay groups devices by account).
const ACCOUNT: &str = "gh:424242";
/// A second, different account — like `example-account` on the buildbox server
/// vs `0xSSfL` on the laptop.
const OTHER_ACCOUNT: &str = "gh:999999";

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_rally")
}

/// A relay process, killed when the test ends.
struct Relay {
    child: Child,
    url: String,
}

impl Relay {
    fn start() -> Relay {
        // Let the relay choose the port (`--port 0`) and report it, instead of
        // picking one here and racing another test for it.
        let mut child = Command::new(bin())
            .args(["relay", "--port", "0"])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let stdout = child.stdout.take().unwrap();
        let mut reader = std::io::BufReader::new(stdout);
        let mut line = String::new();
        use std::io::BufRead;
        reader.read_line(&mut line).unwrap();
        // "rally relay listening on http://127.0.0.1:PORT"
        let url = line
            .split_whitespace()
            .last()
            .filter(|u| u.starts_with("http://"))
            .unwrap_or_else(|| panic!("unexpected relay banner: {line:?}"))
            .to_string();
        // Keep draining stdout so the child never blocks on a full pipe.
        std::thread::spawn(move || {
            let mut sink = String::new();
            while reader.read_line(&mut sink).is_ok_and(|n| n > 0) {
                sink.clear();
            }
        });
        // Wait for the port to answer.
        let addr = url.trim_start_matches("http://").to_string();
        let deadline = Instant::now() + Duration::from_secs(15);
        while Instant::now() < deadline {
            if std::net::TcpStream::connect(&addr).is_ok() {
                return Relay { child, url };
            }
            if let Ok(Some(_)) = child.try_wait() {
                panic!("relay exited before listening");
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("relay never listened on {url}");
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// `rally ...` on one isolated machine, with the account pinned.
fn command(env: &Env, args: &[&str]) -> Command {
    let mut c = env.command(args);
    c.env("RALLY_CONNECT_ACCOUNT", ACCOUNT).env("RALLY_CONNECT_LOGIN", "tester");
    c
}

fn run(env: &Env, args: &[&str]) -> String {
    let out = command(env, args).output().unwrap();
    format!("{}{}", common::text(&out.stdout), common::text(&out.stderr))
}

fn config_path(env: &Env) -> std::path::PathBuf {
    env.path("config").join("rally").join("connect.json")
}

#[test]
fn setup_registers_the_device_and_lists_peers() {
    let relay = Relay::start();
    let a = Env::new();
    let b = Env::new();

    let setup = run(&a, &["connect", "setup", "--relay", &relay.url, "--name", "laptop"]);
    assert!(setup.contains("signed in as tester"), "{setup}");
    assert!(setup.contains(&ACCOUNT), "{setup}");
    assert!(setup.contains("device: laptop"), "{setup}");
    assert!(setup.contains(&relay.url), "{setup}");
    run(&b, &["connect", "setup", "--relay", &relay.url, "--name", "server"]);

    // The device config exists, carries the secret, and is private.
    let cfg = config_path(&a);
    assert!(cfg.exists(), "connect.json at {}", cfg.display());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&cfg).unwrap().permissions().mode();
        assert_eq!(mode & 0o077, 0, "secret must be private: {mode:o}");
    }

    // Same account on both machines → each sees the other.
    let devices = run(&a, &["connect", "devices"]);
    assert!(devices.contains("laptop"), "{devices}");
    assert!(devices.contains("server"), "{devices}");
    // Our own device is marked.
    assert!(devices.lines().any(|l| l.starts_with('*') && l.contains("laptop")), "{devices}");
}

#[test]
fn setup_publishes_harnesses_and_a_public_key() {
    let relay = Relay::start();
    let env = Env::new();
    let out = run(&env, &["connect", "setup", "--relay", &relay.url, "--name", "box"]);
    assert!(out.contains("agents:"), "{out}");

    let cfg: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(config_path(&env)).unwrap()).unwrap();
    assert!(cfg["device"]["harnesses"].is_array(), "{cfg}");
    assert_eq!(cfg["account"], ACCOUNT, "{cfg}");
    // The public key is published to the relay; the secret stays local.
    let public = cfg["device"]["public_key"].as_str().unwrap();
    assert!(public.len() >= 43, "x25519 public key in base64: {public}");
    assert_ne!(cfg["secret"].as_str().unwrap(), public, "secret and public key must differ");

    // Every peer sees the same published key.
    let other = Env::new();
    run(&other, &["connect", "setup", "--relay", &relay.url, "--name", "peer"]);
    let listed = run(&other, &["connect", "devices"]);
    assert!(listed.contains("box"), "{listed}");
}

#[test]
fn devices_from_another_account_are_not_listed() {
    let relay = Relay::start();
    let mine = Env::new();
    let theirs = Env::new();
    run(&mine, &["connect", "setup", "--relay", &relay.url, "--name", "mine"]);

    // A different GitHub account is a different device group, even on the same relay.
    let out = theirs
        .command(&["connect", "setup", "--relay", &relay.url, "--name", "theirs"])
        .env("RALLY_CONNECT_ACCOUNT", OTHER_ACCOUNT)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", common::text(&out.stderr));

    let their_list = run(&theirs, &["connect", "devices"]);
    assert!(their_list.contains("theirs"), "{their_list}");
    assert!(!their_list.contains("mine"), "another account's devices are invisible:\n{their_list}");

    let my_list = run(&mine, &["connect", "devices"]);
    assert!(my_list.contains("mine"), "{my_list}");
    assert!(!my_list.contains("theirs"), "{my_list}");
}

#[test]
fn one_machine_can_join_two_accounts_and_see_both_machines() {
    // This is the real setup: the buildbox server is signed in as one GitHub
    // account and the laptop as another. The laptop registers with both keys,
    // so its login screen lists the server *and* itself in one environment list.
    let relay = Relay::start();
    let server = Env::new();
    let laptop = Env::new();

    let server_setup = server
        .command(&["connect", "setup", "--relay", &relay.url, "--name", "buildbox"])
        .env("RALLY_CONNECT_ACCOUNT", OTHER_ACCOUNT)
        .env("RALLY_CONNECT_LOGIN", "example-account")
        .output()
        .unwrap();
    assert!(server_setup.status.success(), "{}", common::text(&server_setup.stderr));
    let out = common::text(&server_setup.stdout);
    assert!(out.contains("signed in as example-account"), "{out}");
    assert!(out.contains(OTHER_ACCOUNT), "{out}");

    // The laptop signs in to both groups with one command (repeated --account).
    let laptop_setup = laptop
        .command(&[
            "connect",
            "setup",
            "--relay",
            &relay.url,
            "--name",
            "laptop",
            "--account",
            ACCOUNT,
            "--account",
            OTHER_ACCOUNT,
        ])
        .output()
        .unwrap();
    assert!(laptop_setup.status.success(), "{}", common::text(&laptop_setup.stderr));
    let out = common::text(&laptop_setup.stdout);
    assert!(out.contains(ACCOUNT) && out.contains(OTHER_ACCOUNT), "both keys in setup output:\n{out}");

    // The config keeps both registrations, each with its own keypair/token.
    let cfg: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(config_path(&laptop)).unwrap()).unwrap();
    assert_eq!(cfg["account"], ACCOUNT, "{cfg}");
    assert_eq!(cfg["extra"].as_array().unwrap().len(), 1, "{cfg}");
    assert_eq!(cfg["extra"][0]["account"], OTHER_ACCOUNT, "{cfg}");

    // One device list now contains both machines, across the account boundary.
    let list = run(&laptop, &["connect", "devices"]);
    assert!(list.contains("buildbox"), "the remote server is listed:\n{list}");
    assert!(list.contains("laptop"), "the laptop is listed:\n{list}");
}

#[test]
fn comma_separated_accounts_work_too() {
    let relay = Relay::start();
    let env = Env::new();
    let out = env
        .command(&["connect", "setup", "--relay", &relay.url, "--name", "box"])
        .env("RALLY_CONNECT_ACCOUNT", format!("{ACCOUNT},{OTHER_ACCOUNT}"))
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", common::text(&out.stderr));
    let cfg: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(config_path(&env)).unwrap()).unwrap();
    assert_eq!(cfg["extra"].as_array().unwrap().len(), 1, "{cfg}");
    let list = run(&env, &["connect", "devices"]);
    assert!(list.contains("box"), "{list}");
}

#[test]
fn devices_without_config_explain_setup() {
    let env = Env::new();
    let out = run(&env, &["connect", "devices"]);
    assert!(out.contains("rally connect setup"), "{out}");
}

#[test]
fn presence_follows_the_polling_window() {
    let relay = Relay::start();
    let a = Env::new();
    let b = Env::new();
    run(&a, &["connect", "setup", "--relay", &relay.url, "--name", "laptop"]);
    run(&b, &["connect", "setup", "--relay", &relay.url, "--name", "server"]);

    // Registering counts as a sighting; after the 15 s online window with nobody
    // polling, both machines read as offline. This is what makes presence mean
    // "a server is running", not "this device was set up once".
    let stale = wait_for(Duration::from_secs(40), || {
        let now = run(&a, &["connect", "devices"]);
        (now.lines().filter(|l| l.contains("offline")).count() == 2).then_some(now)
    });
    assert!(stale.is_some(), "both devices should age out of the online window:\n{}", stale.unwrap_or_default());

    // `serve` polls the relay, which refreshes `last_seen`: back online.
    let mut serve = command(&b, &["serve", "--port", "0"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let online = wait_for(Duration::from_secs(30), || {
        let now = run(&a, &["connect", "devices"]);
        now.lines().any(|l| l.contains("server") && !l.contains("offline")).then_some(now)
    });
    let _ = serve.kill();
    let _ = serve.wait();
    let online = online.unwrap_or_else(|| panic!("server should be online while serve runs"));
    // The machine that is not serving stays offline.
    assert!(online.lines().any(|l| l.contains("laptop") && l.contains("offline")), "{online}");
}

#[test]
fn relay_answers_health_and_rejects_a_bad_token() {
    let relay = Relay::start();
    let health = http_get(&format!("{}/health", relay.url));
    assert!(health.contains("rally-relay"), "{health}");

    let devices = http_get(&format!("{}/v1/devices?token=nope", relay.url));
    assert!(devices.contains("401"), "{devices}");
}

/// Poll `check` until it returns something, or the deadline passes.
fn wait_for<T>(timeout: Duration, mut check: impl FnMut() -> Option<T>) -> Option<T> {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if let Some(v) = check() {
            return Some(v);
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    check()
}

/// A minimal HTTP/1.1 GET, so the test needs no async runtime.
fn http_get(url: &str) -> String {
    use std::io::Write;
    let rest = url.strip_prefix("http://").unwrap();
    let (host, path) = rest.split_once('/').unwrap();
    let mut stream = std::net::TcpStream::connect(host).unwrap();
    stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    write!(stream, "GET /{path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n").unwrap();
    let mut out = Vec::new();
    let _ = std::io::Read::read_to_end(&mut stream, &mut out);
    String::from_utf8_lossy(&out).to_string()
}

#[test]
fn a_project_travels_through_the_relay_without_ssh() {
    // The whole point of the relay: files move between machines with no SSH,
    // no open port and no shared filesystem. The receiver is `rally serve`.
    let relay = Relay::start();
    let laptop = Env::new();
    let server = Env::new();

    run(&laptop, &["connect", "setup", "--relay", &relay.url, "--name", "laptop"]);
    run(&server, &["connect", "setup", "--relay", &relay.url, "--name", "buildbox"]);

    // A project on the laptop.
    let project = laptop.path("work/demo");
    std::fs::create_dir_all(project.join("src")).unwrap();
    std::fs::write(project.join("README.md"), "hello from the laptop\n").unwrap();
    std::fs::write(project.join("src/main.rs"), "fn main() {}\n").unwrap();
    // Build output must not travel.
    std::fs::create_dir_all(project.join("node_modules/dep")).unwrap();
    std::fs::write(project.join("node_modules/dep/index.js"), "big\n").unwrap();

    // The receiving machine runs `serve`, which is what accepts transfers.
    let mut serve = command(&server, &["serve", "--port", "0"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    // Let it register presence and start polling.
    wait_for(Duration::from_secs(30), || {
        let now = run(&laptop, &["connect", "devices"]);
        now.lines().any(|l| l.contains("buildbox") && !l.contains("offline")).then_some(())
    });

    let out = command(&laptop, &["connect", "share", "buildbox", "--path", project.to_str().unwrap()])
        .current_dir(&project)
        .output()
        .unwrap();
    let text = format!("{}{}", common::text(&out.stdout), common::text(&out.stderr));
    assert!(out.status.success(), "{text}");
    assert!(text.contains("sent"), "{text}");

    // The files land under the receiver's share root. The sender does not wait
    // for an acknowledgement, so poll for them while `serve` keeps accepting.
    let share = server.path("data/rally/share/demo");
    let landed = wait_for(Duration::from_secs(30), || {
        (share.join("README.md").exists() && share.join("src/main.rs").exists()).then_some(())
    });
    let _ = serve.kill();
    let _ = serve.wait();
    assert!(landed.is_some(), "share root at {}\n{text}", share.display());

    // Byte-identical contents.
    assert_eq!(std::fs::read_to_string(share.join("README.md")).unwrap(), "hello from the laptop\n");
    assert_eq!(std::fs::read_to_string(share.join("src/main.rs")).unwrap(), "fn main() {}\n");
    // Build output was excluded.
    assert!(!share.join("node_modules").exists(), "node_modules should not travel");
    // No temporary files are left behind.
    assert!(!share.join("README.md.rally-part").exists());
}
