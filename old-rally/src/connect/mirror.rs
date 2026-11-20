//! Mirror sessions — remote tasks appear as local chats in the sidebar.
//!
//! `launch` sends an encrypted task.start to a device and returns a task id.
//! A background poll thread drains encrypted frames, decrypts them, and
//! yields TaskFrame events that App::update() appends to the mirror chat.

use std::sync::mpsc;
use std::time::Duration;

use anyhow::Result;

use crate::connect::client;
use crate::connect::config::ConnectConfig;
use crate::connect::protocol::{Frame, TaskFrame};

pub struct MirrorPoll {
    pub rx: mpsc::Receiver<(String, TaskFrame)>,
}

/// Send a task to a device, returning its id.
pub fn launch(device_id: &str, prompt: &str, model: Option<&str>) -> Result<String> {
    let config = ConnectConfig::load()?.ok_or_else(|| anyhow::anyhow!("run `rally connect setup` first"))?;
    let keypair = config.keypair()?;
    let devices = client::devices(&config.relay, &config.token)?;
    let recipient = devices
        .iter()
        .find(|d| d.id == device_id)
        .ok_or_else(|| anyhow::anyhow!("device not found: {device_id}"))?;
    let id = format!("task-{}", std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_millis());
    let task = TaskFrame::Start {
        id: id.clone(),
        prompt: prompt.to_string(),
        provider: "opencode".to_string(),
        model: model.map(str::to_string),
    };
    let plain = serde_json::to_vec(&task)?;
    let ciphertext = keypair.encrypt(&recipient.public_key, &plain)?;
    client::send_frame(&config.relay, &Frame {
        from: config.device.id.clone(),
        to: recipient.id.clone(),
        ciphertext,
    })?;
    Ok(id)
}

/// Spawn a background thread that polls the relay for this device's frames,
/// decrypts them with the local keypair, and streams events to `rx`.
pub fn spawn_poll() -> Result<MirrorPoll> {
    let config = ConnectConfig::load()?.ok_or_else(|| anyhow::anyhow!("run `rally connect setup` first"))?;
    let keypair = config.keypair()?;
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || loop {
        let devices = match client::devices(&config.relay, &config.token) {
            Ok(d) => d,
            Err(_) => {
                std::thread::sleep(Duration::from_millis(800));
                continue;
            }
        };
        match client::poll_frames(&config.relay, &config.token, &config.device.id) {
            Ok(frames) => {
                for frame in frames {
                    let Some(sender) = devices.iter().find(|d| d.id == frame.from) else { continue };
                    if let Ok(plain) = keypair.decrypt(&sender.public_key, &frame.ciphertext) {
                        if let Ok(task) = serde_json::from_slice::<TaskFrame>(&plain) {
                            let id = match &task {
                                TaskFrame::Chunk { id, .. }
                                | TaskFrame::Done { id, .. }
                                | TaskFrame::Start { id, .. } => id.clone(),
                            };
                            let _ = tx.send((id, task));
                        }
                    }
                }
            }
            Err(_) => {}
        }
        std::thread::sleep(Duration::from_millis(300));
    });
    Ok(MirrorPoll { rx })
}
