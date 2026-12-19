//! Microphone capture and the small audio helpers around it.
//!
//! Capture shells out to `arecord` (ALSA) and falls back to `parec` (PulseAudio)
//! only when `arecord` is not installed. Both are asked for 16 kHz mono s16 raw
//! audio on stdout.

use std::io::{self, Read};
use std::path::Path;
use std::process::{Child, ChildStdout, Command, Stdio};

use crate::config::Config;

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
    /// Returns fewer bytes only at the end of the stream (the process exited).
    pub fn read_chunk(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let mut filled = 0;
        while filled < buffer.len() {
            match self.stdout.read(&mut buffer[filled..]) {
                Ok(0) => break,
                Ok(read) => filled += read,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error),
            }
        }
        Ok(filled)
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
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
    use super::{dbfs, level, wav_bytes};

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
}
