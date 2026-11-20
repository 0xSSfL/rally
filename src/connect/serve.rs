//! Headless mode (`rally serve`): register as a device, wait for encrypted
//! task.start frames, run the agent locally, stream encrypted chunks back.

use std::io::Read;
use std::process::{Command, Stdio};
use std::time::Duration;

use anyhow::Result;

use crate::connect::client;
use crate::connect::config::ConnectConfig;
use crate::connect::crypto::Keypair;
use crate::connect::protocol::{ Frame, TaskFrame};

pub fn run(_relay: &str, _name: &str) -> Result<()> {
    // Reuse the device registered by `rally connect setup` on this machine.
    let config = ConnectConfig::load()?
        .ok_or_else(|| anyhow::anyhow!("run `rally connect setup` first"))?;
    let identity = crate::connect::identity::github_identity()?;
    let keypair = config.keypair()?;
    println!("rally serve: device {} registered as {}", config.device.name, identity.login);

    loop {
        match client::poll_frames(&config.relay, &config.token, &config.device.id) {
            Ok(frames) => {
                for frame in frames {
                    if let Err(e) = handle_frame(&config, &keypair, &frame) {
                        eprintln!("rally serve: frame error: {e}");
                    }
                }
            }
            Err(e) => eprintln!("rally serve: poll error: {e}"),
        }
        std::thread::sleep(Duration::from_millis(300));
    }
}

fn handle_frame(config: &ConnectConfig, keypair: &Keypair, frame: &Frame) -> Result<()> {
    // The sender's public key is needed to decrypt; look it up in the account.
    let devices = client::devices(&config.relay, &config.token)?;
    let sender = devices
        .iter()
        .find(|d| d.id == frame.from)
        .ok_or_else(|| anyhow::anyhow!("unknown sender {}", frame.from))?;
    let plain = keypair.decrypt(&sender.public_key, &frame.ciphertext)?;
    let task: TaskFrame = serde_json::from_slice(&plain)?;
    let TaskFrame::Start { id, prompt, provider, model } = task else {
        return Ok(());
    };
    // Build the command. Phase 2 supports opencode (the installed CLI).
    let mut cmd = Command::new(&provider);
    cmd.arg("run");
    if let Some(m) = &model {
        cmd.arg("-m").arg(m);
    }
    cmd.arg(&prompt);
    let mut child = cmd
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let mut stdout = child.stdout.take().unwrap();
    let mut buf = [0u8; 8192];
    loop {
        let n = stdout.read(&mut buf)?;
        if n == 0 {
            break;
        }
        let text = String::from_utf8_lossy(&buf[..n]).to_string();
        send(config, keypair, &frame.from, &TaskFrame::Chunk {
            id: id.clone(), text,
        })?;
    }
    let ok = child.wait()?.success();
    send(config, keypair, &frame.from, &TaskFrame::Done { id, ok })?;
    Ok(())
}

fn send(config: &ConnectConfig, keypair: &Keypair, to: &str, task: &TaskFrame) -> Result<()> {
    let devices = client::devices(&config.relay, &config.token)?;
    let recipient = devices
        .iter()
        .find(|d| d.id == to)
        .ok_or_else(|| anyhow::anyhow!("unknown recipient {to}"))?;
    let plain = serde_json::to_vec(task)?;
    let ciphertext = keypair.encrypt(&recipient.public_key, &plain)?;
    client::send_frame(&config.relay, &Frame {
        from: config.device.id.clone(),
        to: to.to_string(),
        ciphertext,
    })
}
