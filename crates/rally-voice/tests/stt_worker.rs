//! Bounded warm-worker behaviour, driven by a fake Python worker.
//!
//! These tests never touch a microphone, a model or the network: the fixture
//! under `tests/fixtures/stt_fake` speaks the production line protocol and
//! selects pathological behaviours from its model argument. They need
//! `python3` on PATH; without it they report a skip.
#![cfg(unix)]

mod stt_common;

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use stt_common::{Fake, missing_python, pid, process_alive};

#[test]
fn no_process_before_dictation_and_the_warm_worker_is_reused() {
    if missing_python() {
        return;
    }
    let fake = Fake::new("echo");
    let worker = fake.worker();
    assert!(fake.lines("pids").is_empty(), "new() must not spawn");

    worker.ensure().expect("ensure starts the worker");
    worker.ensure().expect("ensure reuses a live worker");
    assert_eq!(fake.lines("pids").len(), 1, "ensure must not respawn");

    let one = worker.transcribe(&fake.wav("one.wav")).unwrap();
    let two = worker.transcribe(&fake.wav("two.wav")).unwrap();
    assert!(one.ends_with("one.wav"), "{one}");
    assert!(two.ends_with("two.wav"), "{two}");
    assert_eq!(fake.lines("pids").len(), 1, "requests reuse the warm worker");
    assert_eq!(fake.lines("requests").len(), 2);
}

#[test]
fn startup_noise_is_ignored_until_ready() {
    if missing_python() {
        return;
    }
    let fake = Fake::new("startup_noise");
    let worker = fake.worker();
    worker.ensure().expect("noise before ready is not fatal");
    assert!(worker.transcribe(&fake.wav("a.wav")).unwrap().ends_with("a.wav"));
}

#[test]
fn a_worker_that_exits_before_ready_reports_the_paths() {
    if missing_python() {
        return;
    }
    let fake = Fake::new("eof_before_ready");
    let worker = fake.worker();
    let error = worker.ensure().unwrap_err().to_string();
    assert!(error.contains("exited before it was ready"), "{error}");
    assert!(error.contains("sourceDir="), "{error}");
}

#[test]
fn a_worker_that_fails_to_load_reports_actionable_paths_and_is_not_reused() {
    if missing_python() {
        return;
    }
    let fake = Fake::new("ready_error");
    let worker = fake.worker();
    let error = worker.ensure().unwrap_err().to_string();
    assert!(error.contains("missing"), "{error}");
    assert!(error.contains("voice.modelDir"), "{error}");
    assert!(error.contains("python="), "{error}");
    assert!(error.contains("sourceDir="), "{error}");
    assert!(error.contains("modelDir="), "{error}");
    assert!(error.contains("log="), "{error}");
    assert!(!process_alive(pid(&fake, 0)), "the failed worker must be reaped");
}

#[test]
fn a_worker_that_never_becomes_ready_is_killed_at_the_startup_deadline() {
    if missing_python() {
        return;
    }
    let mut fake = Fake::new("never_ready");
    fake.config.startup_timeout_ms = 1_000;
    let worker = fake.worker();
    let started = Instant::now();
    let error = worker.ensure().unwrap_err().to_string();
    let elapsed = started.elapsed();
    assert!(error.contains("startup timeout"), "{error}");
    assert!(elapsed < Duration::from_secs(5), "ensure blocked for {elapsed:?}");
    // Under heavy load Python may not even have started before the deadline.
    if let Some(first) = fake.lines("pids").first() {
        let first: i32 = first.parse().unwrap();
        assert!(!process_alive(first), "the hung worker must be reaped");
    }
}

#[test]
fn an_oversized_startup_line_is_rejected() {
    if missing_python() {
        return;
    }
    let fake = Fake::new("long_startup_line");
    let worker = fake.worker();
    let error = worker.ensure().unwrap_err().to_string();
    assert!(error.contains("exceeded"), "{error}");
}

#[test]
fn a_hung_request_times_out_and_the_next_request_gets_a_fresh_worker() {
    if missing_python() {
        return;
    }
    let mut fake = Fake::new("hang_once");
    fake.config.transcription_timeout_ms = 300;
    let worker = fake.worker();

    let started = Instant::now();
    let error = worker.transcribe(&fake.wav("first.wav")).unwrap_err().to_string();
    assert!(error.contains("timed out"), "{error}");
    assert!(started.elapsed() < Duration::from_secs(5));

    // The hung worker was discarded; start the replacement under the (larger)
    // startup budget before measuring a request again.
    worker.ensure().expect("a fresh worker starts");
    let text = worker.transcribe(&fake.wav("second.wav")).unwrap();
    assert!(text.ends_with("second.wav"), "{text}");
    assert_eq!(fake.lines("pids").len(), 2, "the hung worker must be replaced");
}

#[test]
fn a_cancelled_request_returns_promptly_and_recovers_on_the_next_recording() {
    if missing_python() {
        return;
    }
    let mut fake = Fake::new("slow_once");
    fake.config.transcription_timeout_ms = 60_000;
    let worker = fake.worker();
    let cancel = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&cancel);
    let requests = fake.state.join("requests");
    let setter = std::thread::spawn(move || {
        // Cancel once the request is really being served, so a loaded machine
        // cannot delay the flag past the fake worker's answer.
        let deadline = Instant::now() + Duration::from_secs(10);
        while !requests.exists() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        flag.store(true, Ordering::SeqCst);
    });

    let started = Instant::now();
    let error = worker
        .transcribe_cancellable(&fake.wav("slow.wav"), &cancel)
        .unwrap_err()
        .to_string();
    let elapsed = started.elapsed();
    setter.join().unwrap();
    assert!(error.contains("cancelled"), "{error}");
    assert!(elapsed < Duration::from_secs(2), "cancel took {elapsed:?}");

    cancel.store(false, Ordering::SeqCst);
    let text = worker.transcribe(&fake.wav("next.wav")).unwrap();
    assert!(text.ends_with("next.wav"), "{text}");
    assert_eq!(fake.lines("pids").len(), 2, "the cancelled worker must be replaced");
}

#[test]
fn a_cancel_before_start_spawns_nothing() {
    let fake = Fake::new("echo");
    let worker = fake.worker();
    let cancel = AtomicBool::new(true);
    let error = worker
        .transcribe_cancellable(&fake.wav("x.wav"), &cancel)
        .unwrap_err()
        .to_string();
    assert!(error.contains("cancelled"), "{error}");
    assert!(fake.lines("pids").is_empty(), "a cancelled request must not spawn");
}

#[test]
fn an_oversized_transcript_line_is_rejected() {
    if missing_python() {
        return;
    }
    let mut fake = Fake::new("oversize_line");
    fake.config.transcription_timeout_ms = 5_000;
    let worker = fake.worker();
    let started = Instant::now();
    let error = worker.transcribe(&fake.wav("big.wav")).unwrap_err().to_string();
    assert!(error.contains("exceeded"), "{error}");
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[test]
fn a_worker_that_dies_mid_request_is_replaced_on_the_next_recording() {
    if missing_python() {
        return;
    }
    let fake = Fake::new("eof_once");
    let worker = fake.worker();
    let error = worker.transcribe(&fake.wav("gone.wav")).unwrap_err().to_string();
    assert!(error.contains("exited"), "{error}");
    let text = worker.transcribe(&fake.wav("next.wav")).unwrap();
    assert!(text.ends_with("next.wav"), "{text}");
    assert_eq!(fake.lines("pids").len(), 2);
}

#[test]
fn an_exited_worker_is_respawned_for_the_next_request() {
    if missing_python() {
        return;
    }
    let fake = Fake::new("restart");
    let worker = fake.worker();
    assert_eq!(worker.transcribe(&fake.wav("a.wav")).unwrap(), "first");
    // The fake exits right after answering; wait for the process to be gone so
    // the next request really has to respawn instead of racing the exit.
    let first = pid(&fake, 0);
    if Path::new("/proc").exists() {
        let deadline = Instant::now() + Duration::from_secs(2);
        while process_alive(first) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
    } else {
        std::thread::sleep(Duration::from_millis(200));
    }
    assert!(worker.transcribe(&fake.wav("b.wav")).unwrap().ends_with("b.wav"));
    assert_eq!(fake.lines("pids").len(), 2);
}

#[test]
fn a_worker_error_line_is_reported() {
    if missing_python() {
        return;
    }
    let fake = Fake::new("request_error");
    let worker = fake.worker();
    let error = worker.transcribe(&fake.wav("bad.wav")).unwrap_err().to_string();
    assert!(error.contains("could not decode"), "{error}");
}

#[test]
fn non_english_and_mixed_scripts_round_trip_exactly() {
    if missing_python() {
        return;
    }
    let fake = Fake::new("utf8");
    let worker = fake.worker();
    let text = worker.transcribe(&fake.wav("utf8.wav")).unwrap();
    // U+2028 is a line separator that is not `\n`, so the line protocol keeps
    // it: one answer can still carry visually multi-line text. A literal
    // newline cannot cross the protocol and is not pretended to.
    assert_eq!(
        text,
        "salam 3likoum، الدارجة مزيانة\u{2028}deuxième ligne — café"
    );
    let bytes = std::fs::read(fake.log_path()).unwrap_or_default();
    let log = String::from_utf8_lossy(&bytes);
    assert!(!log.contains("الدارجة"), "transcripts must never be logged");
    assert!(!log.contains("salam"), "transcripts must never be logged");
}

#[test]
fn blank_worker_lines_are_skipped_before_the_transcript() {
    if missing_python() {
        return;
    }
    let fake = Fake::new("blank_lines");
    let worker = fake.worker();
    assert_eq!(
        worker.transcribe(&fake.wav("blank.wav")).unwrap(),
        "bonjour الدارجة mixed café"
    );
}

#[test]
fn worker_stderr_is_drained_without_blocking_the_transcript() {
    if missing_python() {
        return;
    }
    // More stderr than a socket buffer holds: without the bounded drain the
    // worker would block writing it and never answer.
    let fake = Fake::new("stderr_chatter");
    let worker = fake.worker();
    assert_eq!(
        worker.transcribe(&fake.wav("chatter.wav")).unwrap(),
        "chatter done"
    );
    let bytes = std::fs::read(fake.log_path()).unwrap_or_default();
    let log = String::from_utf8_lossy(&bytes);
    assert!(log.contains("chatter-marker"), "worker stderr should reach the log");
}

#[test]
fn an_idle_worker_past_the_idle_timeout_is_released() {
    if missing_python() {
        return;
    }
    let mut fake = Fake::new("echo");
    fake.config.idle_timeout_ms = 50;
    let worker = fake.worker();
    worker.transcribe(&fake.wav("first.wav")).unwrap();
    let first = pid(&fake, 0);
    if Path::new("/proc").exists() {
        let deadline = Instant::now() + Duration::from_secs(2);
        while process_alive(first) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(!process_alive(first), "the idle worker was not released");
    } else {
        std::thread::sleep(Duration::from_millis(500));
    }
    worker.transcribe(&fake.wav("second.wav")).unwrap();
    assert_eq!(fake.lines("pids").len(), 2, "the released worker must be restarted");
}

#[test]
fn dropping_the_worker_is_bounded_even_when_a_grandchild_keeps_the_sockets_open() {
    if missing_python() {
        return;
    }
    let fake = Fake::new("grandchild");
    let worker = fake.worker();
    worker.ensure().unwrap();
    let marker = fake.state.join("grandchild");
    let deadline = Instant::now() + Duration::from_secs(2);
    while !marker.exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(marker.exists(), "the grandchild did not start");

    let started = Instant::now();
    drop(worker);
    let elapsed = started.elapsed();
    assert!(elapsed < Duration::from_secs(3), "drop blocked for {elapsed:?}");
}

#[test]
fn waiting_for_a_busy_worker_is_bounded() {
    if missing_python() {
        return;
    }
    let mut fake = Fake::new("hang_request");
    fake.config.transcription_timeout_ms = 10_000;
    fake.config.startup_timeout_ms = 2_000;
    let worker = Arc::new(fake.worker());
    let cancel = Arc::new(AtomicBool::new(false));
    let holder = Arc::clone(&worker);
    let holder_cancel = Arc::clone(&cancel);
    let wav = fake.wav("hold.wav");
    let thread =
        std::thread::spawn(move || holder.transcribe_cancellable(&wav, &holder_cancel));
    // The holder keeps the mutex until its request is cancelled; wait until
    // that request is really in flight before contending for the lock.
    let deadline = Instant::now() + Duration::from_secs(5);
    while fake.lines("requests").is_empty() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(!fake.lines("requests").is_empty(), "the holder never sent its request");

    let started = Instant::now();
    let error = worker.ensure().unwrap_err().to_string();
    assert!(error.contains("waiting for the STT worker"), "{error}");
    assert!(
        started.elapsed() < Duration::from_millis(2_500),
        "lock wait took {:?}",
        started.elapsed()
    );
    // Let the holder return so the test does not wait for its long budget.
    cancel.store(true, Ordering::SeqCst);
    let _ = thread.join().unwrap();
}

#[test]
fn a_missing_interpreter_is_named_in_the_error() {
    let mut fake = Fake::new("echo");
    fake.config.python = std::path::PathBuf::from("/nonexistent/rally-python");
    let worker = fake.worker();
    let error = worker.ensure().unwrap_err().to_string();
    assert!(error.contains("/nonexistent/rally-python"), "{error}");
    assert!(error.contains("voice.python"), "{error}");
}

#[test]
fn a_wav_path_with_a_line_break_is_rejected_before_spawning() {
    let fake = Fake::new("echo");
    let worker = fake.worker();
    let error = worker
        .transcribe(Path::new("/tmp/line\nbreak.wav"))
        .unwrap_err()
        .to_string();
    assert!(error.contains("line break"), "{error}");
    assert!(fake.lines("pids").is_empty());
}
