//! Native notification-tone playback.
//!
//! The frontend's WebAudio oscillators are silent on some
//! WebKitGTK/AppImage builds: the `AudioContext` reports `running`
//! and schedules tones, but no audio reaches the output device
//! (bundled GStreamer sink routing), and the deliberately quiet
//! envelope peaks around -20 dBFS at 75% volume. The owner clicked
//! Preview at 75% and heard nothing, with no error anywhere.
//!
//! So the desktop shell plays the tone itself: synthesize the same
//! tone spec as `src-react/lib/sounds.ts` into a small WAV in
//! rally's own cache directory and hand it to the system player
//! (`pw-play`/`paplay` for PipeWire/PulseAudio, then `ffplay`,
//! `aplay`, `afplay` on macOS — the same player family the TUI's
//! attention sounds use). Playback is awaited and the exit status
//! checked, so failure is a real error the UI can show instead of
//! silence. The frontend uses WebAudio only when this command is
//! unavailable (browser dev); a native failure surfaces as an
//! error instead of being masked by a silent WebAudio schedule.

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// One generated tone; mirrors `Tone` in `src-react/lib/sounds.ts`.
struct Tone {
    frequency: f64,
    start: f64,
    duration: f64,
    triangle: bool,
    level: f64,
}

fn tone_spec(kind: &str) -> Option<&'static [Tone]> {
    // Keep in sync with toneSpec() in src-react/lib/sounds.ts.
    match kind {
        "done" => Some(&[
            Tone {
                frequency: 659.25,
                start: 0.0,
                duration: 0.16,
                triangle: false,
                level: 0.8,
            },
            Tone {
                frequency: 880.0,
                start: 0.09,
                duration: 0.24,
                triangle: false,
                level: 0.7,
            },
        ]),
        "error" => Some(&[
            Tone {
                frequency: 220.0,
                start: 0.0,
                duration: 0.18,
                triangle: true,
                level: 0.9,
            },
            Tone {
                frequency: 174.61,
                start: 0.13,
                duration: 0.30,
                triangle: true,
                level: 0.9,
            },
        ]),
        "approval" => Some(&[
            Tone {
                frequency: 739.99,
                start: 0.0,
                duration: 0.12,
                triangle: false,
                level: 0.85,
            },
            Tone {
                frequency: 987.77,
                start: 0.14,
                duration: 0.18,
                triangle: false,
                level: 0.85,
            },
        ]),
        "message" => Some(&[Tone {
            frequency: 783.99,
            start: 0.0,
            duration: 0.14,
            triangle: false,
            level: 0.6,
        }]),
        _ => None,
    }
}

const SAMPLE_RATE: u32 = 44_100;
/// Peak amplitude at volume 1 before per-tone level. The old
/// WebAudio peak (0.16) put 75% volume near -20 dBFS with an
/// exponential decay — inaudible on laptop speakers. 0.55 puts
/// 75% near -10 dBFS: clearly audible, still a nudge.
const PEAK: f64 = 0.55;

/// Render `kind` at `volume` (0–1) as 16-bit mono PCM WAV bytes.
fn render_wav(kind: &str, volume: f64) -> Option<Vec<u8>> {
    let tones = tone_spec(kind)?;
    let volume = volume.clamp(0.0, 1.0);
    let total = tones
        .iter()
        .map(|tone| tone.start + tone.duration)
        .fold(0.0_f64, f64::max)
        + 0.02;
    let frames = (total * SAMPLE_RATE as f64).ceil() as usize;
    let mut samples = vec![0.0_f64; frames];
    for tone in tones {
        let start_frame = (tone.start * SAMPLE_RATE as f64) as usize;
        let tone_frames = (tone.duration * SAMPLE_RATE as f64) as usize;
        let peak = PEAK * volume * tone.level;
        for i in 0..tone_frames {
            let frame = start_frame + i;
            if frame >= frames {
                break;
            }
            let t = i as f64 / SAMPLE_RATE as f64;
            let phase = (tone.frequency * t).fract();
            let wave = if tone.triangle {
                2.0 * (2.0 * phase - 1.0).abs() - 1.0
            } else {
                (2.0 * std::f64::consts::PI * tone.frequency * t).sin()
            };
            // 15ms attack, then exponential decay to near-zero.
            let attack = (t / 0.015).min(1.0);
            let decay = (-3.0 * t / tone.duration).exp();
            samples[frame] += peak * attack * decay * wave;
        }
    }
    let data_len = (frames * 2) as u32;
    let mut wav = Vec::with_capacity(44 + data_len as usize);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data_len).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes()); // fmt chunk size
    wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
    wav.extend_from_slice(&1u16.to_le_bytes()); // mono
    wav.extend_from_slice(&SAMPLE_RATE.to_le_bytes());
    wav.extend_from_slice(&(SAMPLE_RATE * 2).to_le_bytes()); // byte rate
    wav.extend_from_slice(&2u16.to_le_bytes()); // block align
    wav.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_len.to_le_bytes());
    for sample in samples {
        let value = (sample.clamp(-1.0, 1.0) * i16::MAX as f64) as i16;
        wav.extend_from_slice(&value.to_le_bytes());
    }
    Some(wav)
}

/// Player candidates in order: PipeWire/PulseAudio first (the
/// owner's Arch/dwm stack), then ffmpeg, ALSA, macOS.
fn players(path: &str) -> Vec<(&'static str, Vec<String>)> {
    if cfg!(target_os = "macos") {
        return vec![("afplay", vec![path.to_string()])];
    }
    vec![
        ("pw-play", vec![path.to_string()]),
        ("paplay", vec![path.to_string()]),
        (
            "ffplay",
            vec![
                "-nodisp".into(),
                "-autoexit".into(),
                "-loglevel".into(),
                "quiet".into(),
                path.to_string(),
            ],
        ),
        ("aplay", vec!["-q".into(), path.to_string()]),
    ]
}

/// How long one player may run before it is killed. Tones are
/// under half a second; a player still running after this is hung
/// (suspended PipeWire, busy device), not playing.
const PLAYER_TIMEOUT: Duration = Duration::from_secs(3);
/// A player that ran at least this long before exiting non-zero
/// almost certainly made sound; chaining to the next player (or
/// the WebAudio fallback) would replay the tone.
const PLAUSIBLE_PLAYBACK: Duration = Duration::from_millis(400);

/// Play `path` with the first player that works. Spawn errors and
/// immediate failures chain to the next player; a hung player is
/// killed at [`PLAYER_TIMEOUT`] and counts as failure; a late
/// non-zero exit counts as played (no replay). Returns the
/// collected failures when none works.
fn play_file(path: &PathBuf) -> Result<(), String> {
    let path_str = path.to_string_lossy().into_owned();
    let mut failures = Vec::new();
    for (cmd, args) in players(&path_str) {
        let started = Instant::now();
        let mut child = match Command::new(cmd)
            .args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            Ok(child) => child,
            Err(error) => {
                failures.push(format!("{cmd}: {error}"));
                continue;
            }
        };
        loop {
            match child.try_wait() {
                Ok(Some(status)) => {
                    if status.success() || started.elapsed() >= PLAUSIBLE_PLAYBACK {
                        return Ok(());
                    }
                    failures.push(format!("{cmd} exited {status}"));
                    break;
                }
                Ok(None) => {
                    if started.elapsed() >= PLAYER_TIMEOUT {
                        let _ = child.kill();
                        let _ = child.wait();
                        failures.push(format!("{cmd} timed out"));
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(20));
                }
                Err(error) => {
                    failures.push(format!("{cmd}: {error}"));
                    break;
                }
            }
        }
    }
    Err(format!(
        "no audio player could play the sound ({})",
        failures.join("; ")
    ))
}

static PLAY_COUNTER: AtomicU64 = AtomicU64::new(0);

fn play(kind: &str, volume: f64) -> Result<(), String> {
    if !volume.is_finite() {
        return Err("volume must be finite".to_string());
    }
    let wav = render_wav(kind, volume).ok_or_else(|| format!("unknown sound kind: {kind}"))?;
    let dir = rally_util::Global::resolve().cache.join("sounds");
    std::fs::create_dir_all(&dir).map_err(|e| format!("sound cache: {e}"))?;
    // Unique file per invocation: concurrent previews/events must
    // never truncate a WAV another player is reading, and a fresh
    // name cannot be a pre-planted symlink. Removed after playback.
    let unique = PLAY_COUNTER.fetch_add(1, Ordering::Relaxed);
    let path = dir.join(format!("{kind}-{}-{unique}.wav", std::process::id()));
    // create_new: never follow a pre-planted symlink at this name.
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(|e| format!("sound cache: {e}"))?;
    use std::io::Write;
    file.write_all(&wav)
        .map_err(|e| format!("sound cache: {e}"))?;
    drop(file);
    let result = play_file(&path);
    let _ = std::fs::remove_file(&path);
    result
}

/// `play_notification_sound` — native tone playback for the
/// settings Preview buttons and real events. Awaited: resolves
/// only after the player finished, errors when no player works.
#[tauri::command]
pub async fn play_notification_sound(kind: String, volume: f64) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || play(&kind, volume))
        .await
        .map_err(|e| format!("sound task: {e}"))?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_a_valid_wav_for_every_kind() {
        for kind in ["done", "error", "approval", "message"] {
            let wav = render_wav(kind, 0.75).expect(kind);
            assert_eq!(&wav[0..4], b"RIFF");
            assert_eq!(&wav[8..12], b"WAVE");
            let data_len = u32::from_le_bytes(wav[40..44].try_into().unwrap()) as usize;
            assert_eq!(wav.len(), 44 + data_len);
            assert!(data_len > 0);
        }
        assert!(render_wav("nope", 0.5).is_none());
    }

    #[test]
    fn peak_at_75_percent_is_audible_not_minus_20_dbfs() {
        let wav = render_wav("approval", 0.75).unwrap();
        let peak = wav[44..]
            .chunks_exact(2)
            .map(|b| i16::from_le_bytes([b[0], b[1]]).unsigned_abs())
            .max()
            .unwrap() as f64
            / i16::MAX as f64;
        // ~0.55 * 0.75 * 0.85 = 0.35 before decay/attack losses.
        assert!(peak > 0.2, "peak {peak} too quiet");
        assert!(peak < 0.6, "peak {peak} too loud");
    }

    #[test]
    fn volume_scales_and_zero_is_silent() {
        let quiet = render_wav("done", 0.0).unwrap();
        assert!(quiet[44..].iter().all(|&b| b == 0));
        let half = render_wav("done", 0.5).unwrap();
        let full = render_wav("done", 1.0).unwrap();
        let peak = |wav: &[u8]| {
            wav[44..]
                .chunks_exact(2)
                .map(|b| i16::from_le_bytes([b[0], b[1]]).unsigned_abs())
                .max()
                .unwrap()
        };
        assert!(peak(&full) > peak(&half));
    }
}
