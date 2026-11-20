//! Relay roundtrip: register two devices under one GitHub account, send an
//! encrypted frame, and confirm only the recipient can decrypt it.

use rally::connect::crypto::Keypair;
use rally::connect::protocol::{Device, Frame, RegisterRequest};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::process::{Child, Command};
use std::time::Duration;

fn spawn_relay(port: u16) -> Child {
    Command::new(env!("CARGO_BIN_EXE_rally"))
        .arg("relay")
        .arg("--port")
        .arg(port.to_string())
        .spawn()
        .unwrap()
}

fn http(method: &str, path: &str, body: Option<&str>, port: u16) -> String {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    let body = body.unwrap_or("");
    write!(
        s,
        "{method} {path} HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
    let mut out = String::new();
    s.read_to_string(&mut out).unwrap();
    out.split("\r\n\r\n").nth(1).unwrap_or("").to_string()
}

#[test]
fn relay_forwards_encrypted_frames_in_one_account() {
    let port = 17801;
    let mut relay = spawn_relay(port);
    std::thread::sleep(Duration::from_millis(300));

    let alice_key = Keypair::generate();
    let bob_key = Keypair::generate();
    let account = "gh:42";

    // Register both devices under the same account.
    let reg_alice = serde_json::to_string(&RegisterRequest {
        account: account.to_string(),
        device: Device {
            id: "alice".into(),
            name: "laptop".into(),
            public_key: alice_key.public_b64(),
            harnesses: vec![],
            last_seen: 0,
        },
    }).unwrap();
    let res = http("POST", "/v1/register", Some(&reg_alice), port);
    let token: serde_json::Value = serde_json::from_str(&res).unwrap();
    let token = token["token"].as_str().unwrap();

    let reg_bob = serde_json::to_string(&RegisterRequest {
        account: account.to_string(),
        device: Device {
            id: "bob".into(),
            name: "server".into(),
            public_key: bob_key.public_b64(),
            harnesses: vec![],
            last_seen: 0,
        },
    }).unwrap();
    http("POST", "/v1/register", Some(&reg_bob), port);

    // Both devices are visible under the account.
    let devices = http("GET", &format!("/v1/devices?token={token}"), None, port);
    let list: serde_json::Value = serde_json::from_str(&devices).unwrap();
    assert_eq!(list["devices"].as_array().unwrap().len(), 2);

    // Alice encrypts a task for Bob and sends it through the relay.
    let plain = b"run codex on this prompt";
    let ct = alice_key.encrypt(&bob_key.public_b64(), plain).unwrap();
    let frame = serde_json::to_string(&Frame {
        from: "alice".into(),
        to: "bob".into(),
        ciphertext: ct.clone(),
    }).unwrap();
    http("POST", "/v1/frame", Some(&frame), port);

    // Bob reads his frames and decrypts with Alice's public key.
    let frames = http("GET", &format!("/v1/frames?token={token}&device=bob"), None, port);
    let frames: Vec<Frame> = serde_json::from_str(&frames).unwrap();
    assert_eq!(frames.len(), 1);
    let decrypted = bob_key.decrypt(&alice_key.public_b64(), &frames[0].ciphertext).unwrap();
    assert_eq!(decrypted, plain);

    relay.kill().unwrap();
}
