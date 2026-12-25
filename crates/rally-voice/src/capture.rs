//! Microphone capture and the small audio helpers around it.
//!
//! Capture shells out to `arecord` (ALSA) and falls back to `parec` (PulseAudio)
//! only when `arecord` is not installed. Both are asked for 16 kHz mono s16 raw
//! audio on stdout.
//!
//! Reads are polled with a deadline (Unix), so a microphone that stops
//! delivering data cannot block the session forever, and recorded WAV files are
//! created privately and uniquely, then removed by RAII unless kept.

use std::fs::File;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::config::Config;

/// One poll slice: how often a blocked read re-checks the stop flags.
const POLL_SLICE: Duration = Duration::from_millis(50);
/// How long [`Capture`]'s drop waits for the killed child to be reaped.
const KILL_WAIT: Duration = Duration::from_millis(200);

static NEXT_WAV: AtomicU64 = AtomicU64::new(1);

/// What one [`Capture::read_chunk`] call produced.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadOutcome {
    /// `n` bytes were written into the buffer (fewer than asked only at EOF).
    Data(usize),
    /// The capture process closed its stream.
    Eof,
    /// No audio arrived within the deadline.
    TimedOut,
    /// The caller asked to stop capture.
    Stopped,
}

/// A running capture process; its stdout is 16 kHz mono s16 raw audio.
pub struct Capture {
    child: Child,
    stdout: ChildStdout,
}

impl Capture {
    /// Start capturing. `arecord` is tried first; `parec` only on `NotFound`.
    pub fn spawn(config: &Config) -> anyhow::Result<Self> {
        let mut arecord = Command::new("arecord");
        arecord.args(["-q", "-f", "S16_LE", "-r", "16000", "-c", "1", "-t", "raw"]);
        if let Some(device) = &config.device {
            arecord.arg("-D").arg(device);
        }
        match Self::launch(&mut arecord) {
            Ok(capture) => Ok(capture),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                tracing::warn!(
                    target: "rally_voice::capture",
                    "arecord not found, falling back to parec"
                );
                let mut parec = Command::new("parec");
                parec.args([
                    "--format=s16le",
                    "--rate=16000",
                    "--channels=1",
                    "--latency-msec=50",
                ]);
                Self::launch(&mut parec).map_err(|error| {
                    anyhow::anyhow!("failed to start audio capture (arecord, then parec): {error}")
                })
            }
            Err(error) => Err(anyhow::anyhow!("failed to start arecord: {error}")),
        }
    }

    fn launch(command: &mut Command) -> io::Result<Self> {
        let mut child = command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let stdout = child.stdout.take().expect("stdout was piped");
        Ok(Self { child, stdout })
    }

    /// Fill `buffer` with the next chunk, looping over short reads.
    ///
    /// `timeout` is a deadline for this chunk that does not depend on data
    /// arriving: `TimedOut` is returned when it expires. `stop` is consulted
    /// between poll slices, so a finish/cancel request is honoured within one
    /// slice even while the microphone is silent.
    pub fn read_chunk(
        &mut self,
        buffer: &mut [u8],
        timeout: Duration,
        stop: &dyn Fn() -> bool,
    ) -> io::Result<ReadOutcome> {
        let started = Instant::now();
        let mut filled = 0;
        while filled < buffer.len() {
            if stop() {
                return Ok(if filled > 0 {
                    ReadOutcome::Data(filled)
                } else {
                    ReadOutcome::Stopped
                });
            }
            let elapsed = started.elapsed();
            if elapsed >= timeout {
                return Ok(if filled > 0 {
                    ReadOutcome::Data(filled)
                } else {
                    ReadOutcome::TimedOut
                });
            }
            let wait = timeout.saturating_sub(elapsed).min(POLL_SLICE);
            if !self.wait_readable(wait)? {
                continue;
            }
            match self.stdout.read(&mut buffer[filled..]) {
                Ok(0) => {
                    return Ok(if filled > 0 {
                        ReadOutcome::Data(filled)
                    } else {
                        ReadOutcome::Eof
                    });
                }
                Ok(read) => filled += read,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error),
            }
        }
        Ok(ReadOutcome::Data(filled))
    }

    fn wait_readable(&self, timeout: Duration) -> io::Result<bool> {
        #[cfg(unix)]
        {
            use std::os::unix::io::AsRawFd;
            poll_readable(self.stdout.as_raw_fd(), timeout)
        }
        #[cfg(not(unix))]
        {
            let _ = timeout;
            Ok(true)
        }
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        let _ = self.child.kill();
        // Bounded reap: a wedged child must not hang the session thread (and
        // through it, `Session::drop`). If it does not die in time it is left
        // to the OS rather than waited on forever.
        let deadline = Instant::now() + KILL_WAIT;
        loop {
            match self.child.try_wait() {
                Ok(Some(_)) => return,
                Ok(None) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(5));
                }
                _ => return,
            }
        }
    }
}

/// Wait until `fd` is readable or `timeout` expires. Returns false on timeout.
#[cfg(unix)]
fn poll_readable(fd: i32, timeout: Duration) -> io::Result<bool> {
    let mut poll_fd = libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    };
    let millis = timeout.as_millis().min(i32::MAX as u128) as i32;
    loop {
        let ready = unsafe { libc::poll(&mut poll_fd, 1, millis) };
        if ready < 0 {
            let error = io::Error::last_os_error();
            if error.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(error);
        }
        return Ok(ready > 0);
    }
}

/// A private WAV file that deletes itself unless [`TempWav::keep`] is called.
///
/// The file is opened with `create_new` and mode 0600 inside a directory that
/// is created 0700 and owned by the current user, so two simultaneous sessions
/// can never collide or read each other's audio. A process killed with SIGKILL
/// cannot run `Drop`: such a WAV stays behind in the cache directory and has to
/// be removed by hand. That is the honest limit of user-space cleanup.
pub struct TempWav {
    path: PathBuf,
    file: Option<File>,
    keep: bool,
}

impl TempWav {
    /// Create a new uniquely named WAV in `dir`, creating `dir` privately.
    pub fn create(dir: &Path, id: u64) -> io::Result<Self> {
        ensure_private_dir(dir)?;
        for _ in 0..32 {
            let name = format!(
                "voice-{id}-{}-{:016x}.wav",
                std::process::id(),
                random_token()
            );
            let path = dir.join(name);
            match open_private_new(&path) {
                Ok(file) => {
                    return Ok(Self {
                        path,
                        file: Some(file),
                        keep: false,
                    });
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            }
        }
        Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!("could not create a unique WAV in {}", dir.display()),
        ))
    }

    /// The file's path; valid until the value is dropped or kept.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Write the captured PCM as a WAV and flush it to the OS.
    ///
    /// A failure leaves a partial file behind only until this value is
    /// dropped; `Drop` removes it.
    pub fn write_wav(&mut self, pcm: &[u8]) -> io::Result<()> {
        let file = self
            .file
            .as_mut()
            .ok_or_else(|| io::Error::other("WAV file is already closed"))?;
        file.write_all(&wav_bytes(pcm, 16_000))?;
        file.flush()
    }

    /// Close the file and hand its path to the caller: it will not be deleted.
    pub fn keep(mut self) -> PathBuf {
        self.keep = true;
        self.file = None;
        self.path.clone()
    }
}

impl Drop for TempWav {
    fn drop(&mut self) {
        self.file = None;
        if !self.keep {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

fn open_private_new(path: &Path) -> io::Result<File> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)
}

/// Create `dir` (and parents) as a private directory and refuse to write
/// private audio into one owned by somebody else.
fn ensure_private_dir(dir: &Path) -> io::Result<()> {
    let existed = dir.exists();
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(dir)?;
    let metadata = std::fs::metadata(dir)?;
    if !metadata.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!("{} exists and is not a directory", dir.display()),
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let uid = unsafe { libc::geteuid() };
        if metadata.uid() != uid {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("{} is not owned by the current user", dir.display()),
            ));
        }
        let mode = metadata.mode() & 0o777;
        if !existed {
            // The umask may have widened nothing, but be exact about privacy.
            if mode != 0o700 {
                std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
            }
        } else if mode & 0o077 != 0 {
            tracing::warn!(
                target: "rally_voice::capture",
                dir = %dir.display(),
                mode = %format!("{mode:o}"),
                "voice audio directory is readable by other users"
            );
        }
    }
    Ok(())
}

/// A token that is unpredictable enough to make the `create_new` retry loop
/// collision-free in practice. `/dev/urandom` is used when available, with a
/// time/pid/counter fallback for platforms without it.
fn random_token() -> u64 {
    let mut bytes = [0u8; 8];
    if let Ok(mut urandom) = File::open("/dev/urandom") {
        if urandom.read_exact(&mut bytes).is_ok() {
            return u64::from_le_bytes(bytes);
        }
    }
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos() as u64)
        .unwrap_or(0);
    nanos ^ ((std::process::id() as u64) << 32) ^ NEXT_WAV.fetch_add(1, Ordering::Relaxed)
}

/// RMS level of 16-bit little-endian mono samples, in dBFS.
pub fn dbfs(samples: &[u8]) -> f64 {
    let mut sum = 0.0f64;
    let mut count = 0u64;
    for sample in samples.chunks_exact(2) {
        let value = i16::from_le_bytes([sample[0], sample[1]]) as f64 / 32768.0;
        sum += value * value;
        count += 1;
    }
    if count == 0 {
        return f64::NEG_INFINITY;
    }
    let rms = (sum / count as f64).sqrt();
    if rms <= 0.0 {
        f64::NEG_INFINITY
    } else {
        20.0 * rms.log10()
    }
}

/// Map dBFS to the 0..=1 level the UI draws: -60 dBFS is 0, 0 dBFS is 1.
pub fn level(dbfs: f64) -> f32 {
    if !dbfs.is_finite() {
        return 0.0;
    }
    (((dbfs + 60.0) / 60.0).clamp(0.0, 1.0)) as f32
}

/// Build a RIFF/WAVE file: 16-bit PCM, mono, at `sample_rate`.
pub fn wav_bytes(pcm: &[u8], sample_rate: u32) -> Vec<u8> {
    let pcm = &pcm[..pcm.len() & !1];
    let data_len = pcm.len() as u32;
    let channels = 1u16;
    let bits = 16u16;
    let block_align = channels * bits / 8;
    let byte_rate = sample_rate * block_align as u32;

    let mut wav = Vec::with_capacity(44 + pcm.len());
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data_len).to_le_bytes());
    wav.extend_from_slice(b"WAVE");
    wav.extend_from_slice(b"fmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&channels.to_le_bytes());
    wav.extend_from_slice(&sample_rate.to_le_bytes());
    wav.extend_from_slice(&byte_rate.to_le_bytes());
    wav.extend_from_slice(&block_align.to_le_bytes());
    wav.extend_from_slice(&bits.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_len.to_le_bytes());
    wav.extend_from_slice(pcm);
    wav
}

/// Write captured raw audio as a 16 kHz mono s16 WAV, creating its directory.
///
/// Kept for callers that already own the destination path; the recording
/// session uses [`TempWav`] so its file is private and self-cleaning.
pub fn write_wav(path: &Path, pcm: &[u8]) -> io::Result<()> {
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, wav_bytes(pcm, 16_000))
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{Duration, Instant};

    use super::{Capture, ReadOutcome, TempWav, dbfs, level, wav_bytes};

    static NEXT_SCRATCH: AtomicU64 = AtomicU64::new(1);

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "rally-voice-capture-{tag}-{}-{}",
            std::process::id(),
            NEXT_SCRATCH.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[cfg(unix)]
    fn mode(path: &Path) -> u32 {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    fn u16_at(bytes: &[u8], at: usize) -> u16 {
        u16::from_le_bytes(bytes[at..at + 2].try_into().unwrap())
    }

    fn u32_at(bytes: &[u8], at: usize) -> u32 {
        u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
    }

    #[test]
    fn wav_header_describes_16khz_mono_s16() {
        let pcm = [0u8, 0, 1, 0, 2, 0];
        let wav = wav_bytes(&pcm, 16_000);

        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(u32_at(&wav, 4), 36 + pcm.len() as u32);
        assert_eq!(&wav[8..12], b"WAVE");
        assert_eq!(&wav[12..16], b"fmt ");
        assert_eq!(u32_at(&wav, 16), 16);
        assert_eq!(u16_at(&wav, 20), 1, "PCM format");
        assert_eq!(u16_at(&wav, 22), 1, "mono");
        assert_eq!(u32_at(&wav, 24), 16_000, "sample rate");
        assert_eq!(u32_at(&wav, 28), 32_000, "byte rate");
        assert_eq!(u16_at(&wav, 32), 2, "block align");
        assert_eq!(u16_at(&wav, 34), 16, "bits per sample");
        assert_eq!(&wav[36..40], b"data");
        assert_eq!(u32_at(&wav, 40), pcm.len() as u32);
        assert_eq!(&wav[44..], &pcm);
    }

    #[test]
    fn wav_data_is_sample_aligned() {
        let wav = wav_bytes(&[1, 2, 3], 16_000);
        assert_eq!(u32_at(&wav, 40), 2);
        assert_eq!(&wav[44..], &[1, 2]);
        assert_eq!(wav.len(), 46);
    }

    #[test]
    fn digital_silence_is_negative_infinity() {
        assert_eq!(dbfs(&[0, 0, 0, 0]), f64::NEG_INFINITY);
        assert_eq!(dbfs(&[]), f64::NEG_INFINITY);
        assert_eq!(level(f64::NEG_INFINITY), 0.0);
    }

    #[test]
    fn full_scale_is_about_zero_dbfs_and_half_scale_is_minus_six() {
        let full = dbfs(&[0xFF, 0x7F, 0xFF, 0x7F]);
        assert!(full.abs() < 0.01, "{full}");
        assert!((level(full) - 1.0).abs() < 0.01);

        let half = dbfs(&[0x00, 0x40, 0x00, 0x40]);
        assert!((half - -6.0206).abs() < 0.01, "{half}");
        assert!((level(half) - 0.9).abs() < 0.01);
    }

    #[test]
    fn level_is_clamped_to_the_unit_range() {
        assert_eq!(level(-100.0), 0.0);
        assert_eq!(level(10.0), 1.0);
    }

    #[test]
    fn temp_wav_files_are_private_and_collision_free() {
        let root = scratch("private");
        let dir = root.join("voice");
        let first = TempWav::create(&dir, 7).unwrap();
        let second = TempWav::create(&dir, 7).unwrap();
        assert_ne!(
            first.path(),
            second.path(),
            "same session id must still get distinct files"
        );
        assert!(first.path().exists());
        assert!(second.path().exists());
        #[cfg(unix)]
        {
            assert_eq!(mode(&dir), 0o700, "audio directory is private");
            assert_eq!(mode(first.path()), 0o600, "audio file is private");
            assert_eq!(mode(second.path()), 0o600, "audio file is private");
        }
        drop(first);
        drop(second);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_partial_write_is_cleaned_up_on_drop() {
        let root = scratch("partial");
        let mut wav = TempWav::create(&root, 1).unwrap();
        wav.write_wav(&[1, 2, 3]).unwrap();
        let path = wav.path().to_path_buf();
        assert!(path.exists());
        drop(wav);
        assert!(!path.exists(), "partial WAV is removed");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn keep_leaves_the_file_and_unrelated_files_alone() {
        let root = scratch("keep");
        let unrelated = root.join("unrelated.txt");
        std::fs::write(&unrelated, b"mine").unwrap();
        let mut wav = TempWav::create(&root, 2).unwrap();
        wav.write_wav(&[4, 5]).unwrap();
        let kept = wav.keep();
        assert!(kept.exists(), "explicitly kept WAV survives");
        assert!(unrelated.exists(), "unrelated file is never deleted");

        let bytes = std::fs::read(&kept).unwrap();
        assert_eq!(&bytes[0..4], b"RIFF");
        assert_eq!(u32_at(&bytes, 40), 2);

        std::fs::remove_file(kept).unwrap();
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    fn capture_of(command: &mut Command) -> Capture {
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child = command.spawn().unwrap();
        let stdout = child.stdout.take().unwrap();
        Capture { child, stdout }
    }

    #[test]
    #[cfg(unix)]
    fn a_silent_capture_times_out_instead_of_blocking() {
        let mut command = Command::new("sleep");
        command.arg("5");
        let mut capture = capture_of(&mut command);
        let mut buffer = [0u8; 16];
        let started = Instant::now();
        let outcome = capture
            .read_chunk(&mut buffer, Duration::from_millis(120), &|| false)
            .unwrap();
        assert_eq!(outcome, ReadOutcome::TimedOut);
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[test]
    #[cfg(unix)]
    fn a_capture_read_stops_when_asked() {
        let mut command = Command::new("sleep");
        command.arg("5");
        let mut capture = capture_of(&mut command);
        let mut buffer = [0u8; 16];
        let outcome = capture
            .read_chunk(&mut buffer, Duration::from_secs(5), &|| true)
            .unwrap();
        assert_eq!(outcome, ReadOutcome::Stopped);
    }

    #[test]
    #[cfg(unix)]
    fn a_capture_read_returns_data_then_eof() {
        let mut command = Command::new("sh");
        command.arg("-c").arg("printf '\\001\\002\\003\\004'");
        let mut capture = capture_of(&mut command);
        let mut buffer = [0u8; 4];
        let first = capture
            .read_chunk(&mut buffer, Duration::from_secs(5), &|| false)
            .unwrap();
        assert_eq!(first, ReadOutcome::Data(4));
        assert_eq!(buffer, [1, 2, 3, 4]);
        let second = capture
            .read_chunk(&mut buffer, Duration::from_secs(5), &|| false)
            .unwrap();
        assert_eq!(second, ReadOutcome::Eof);
    }
}
