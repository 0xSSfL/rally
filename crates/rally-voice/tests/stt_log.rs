//! The warm worker's log file, in its own test binary so the shared cache
//! directory has no other worker writing to it.
#![cfg(unix)]

mod stt_common;

use stt_common::Fake;

#[test]
fn the_worker_log_is_private_and_bounded() {
    if stt_common::missing_python() {
        return;
    }
    let mut fake = Fake::new("stderr_flood");
    // Long enough for the drain to hit the byte budget (64 KiB per 50 ms
    // read slice), then the hung request is killed at the deadline.
    fake.config.transcription_timeout_ms = 1_500;
    let worker = fake.worker();
    let _ = worker.transcribe(&fake.wav("flood.wav"));

    let metadata = std::fs::metadata(fake.log_path()).expect("the worker log exists");
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(metadata.permissions().mode() & 0o777, 0o600);
    assert!(
        metadata.len() > 128 * 1024,
        "worker stderr was not drained: {} bytes",
        metadata.len()
    );
    assert!(
        metadata.len() <= 1024 * 1024,
        "log grew past its byte budget: {} bytes",
        metadata.len()
    );
}
