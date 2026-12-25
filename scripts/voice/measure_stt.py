#!/usr/bin/env python3
"""Opt-in STT worker measurement on an explicit local corpus.

The runner itself never records audio, downloads a model or opens a network
connection. The worker it launches is external code: it gets offline hints in
its environment (HF_HUB_OFFLINE, TRANSFORMERS_OFFLINE, HF_DATASETS_OFFLINE,
PIP_NO_INDEX), but those are advisory, not a sandbox, so a worker can still try
to download something or write whatever it likes to stderr. Every path is
explicit; nothing is discovered or guessed.

    python3 scripts/voice/measure_stt.py \
        --python /path/to/python --source /path/to/voice-agent/src \
        --model base --model-dir /path/to/models \
        --corpus corpus.tsv --runs 3 --json measurements.json

The native helper can be measured instead of the Python worker (no Python
interpreter is involved):

    python3 scripts/voice/measure_stt.py \
        --native-bin target/release/rally \
        --model base --model-path /path/to/ggml-base.bin \
        --corpus corpus.tsv --runs 3

`corpus.tsv` holds one `wav<TAB>reference transcript` per line (`#` comments,
UTF-8, so Darija, French and mixed text are fine). `--corpus` may also be a
directory of `*.wav` files, in which case no reference is available and the
word error rate is reported as unavailable. Nothing else is inferred.

Reported when the platform exposes it: cold start (spawn to ready), warm
elapsed time per request, worker CPU seconds split into startup and requests,
idle RSS, peak RSS, real-time factor and word error rate. Missing metrics are
listed with a reason instead of being estimated. The runner never prints or
stores transcripts itself, only their lengths; the worker's inherited stderr
is not intercepted.

Exit codes: 0 a measurement was produced, 2 nothing could be measured (the
reason is in the JSON).
"""
import argparse
import json
import math
import os
import select
import shutil
import subprocess
import sys
import time
import wave
from pathlib import Path

MAX_LINE = 1024 * 1024
# Largest single write attempt: the fd is non-blocking, so this only bounds how
# much of a large request one syscall can carry.
WRITE_CHUNK = 64 * 1024

# Advisory only: the external worker is not sandboxed by this runner.
OFFLINE_HINTS = {
    "HF_HUB_OFFLINE": "1",
    "TRANSFORMERS_OFFLINE": "1",
    "HF_DATASETS_OFFLINE": "1",
    "PIP_NO_INDEX": "1",
}


class LineReader:
    """Read newline-terminated worker lines with a deadline, without a thread."""

    def __init__(self, stream):
        self.stream = stream
        self.buffer = b""

    def read_line(self, timeout):
        deadline = time.monotonic() + timeout
        while b"\n" not in self.buffer:
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise TimeoutError("worker line timed out")
            ready, _, _ = select.select([self.stream], [], [], remaining)
            if not ready:
                raise TimeoutError("worker line timed out")
            chunk = os.read(self.stream.fileno(), 65536)
            if not chunk:
                if not self.buffer:
                    return None
                break
            self.buffer += chunk
            if len(self.buffer) > MAX_LINE:
                raise ValueError(f"worker line exceeded {MAX_LINE} bytes")
        line, separator, rest = self.buffer.partition(b"\n")
        self.buffer = rest if separator else b""
        return line.decode("utf-8", "replace")


def read_status(pid):
    values = {}
    try:
        with open(f"/proc/{pid}/status", encoding="utf-8") as handle:
            for line in handle:
                key, _, value = line.partition(":")
                if key in ("VmRSS", "VmHWM"):
                    values[key] = int(value.split()[0])
    except (OSError, ValueError):
        return values
    return values


def read_cpu_seconds(pid):
    try:
        with open(f"/proc/{pid}/stat", encoding="utf-8") as handle:
            fields = handle.read().rsplit(") ", 1)[1].split()
        ticks = int(fields[11]) + int(fields[12])
        return ticks / os.sysconf("SC_CLK_TCK")
    except (OSError, ValueError, IndexError):
        return None


def wav_seconds(path):
    try:
        with wave.open(path, "rb") as handle:
            rate = handle.getframerate()
            return handle.getnframes() / float(rate) if rate else None
    except (wave.Error, OSError, EOFError):
        return None


def words(text):
    return text.split()


def edit_distance(reference, hypothesis):
    previous = list(range(len(hypothesis) + 1))
    for i, left in enumerate(reference, 1):
        current = [i]
        for j, right in enumerate(hypothesis, 1):
            current.append(
                min(previous[j] + 1, current[j - 1] + 1, previous[j - 1] + (left != right))
            )
        previous = current
    return previous[-1]


def word_error_rate(reference, hypothesis):
    reference_words = words(reference)
    if not reference_words:
        return None
    return edit_distance(reference_words, words(hypothesis)) / len(reference_words)


def median(values):
    values = sorted(values)
    if not values:
        return None
    middle = len(values) // 2
    if len(values) % 2:
        return values[middle]
    return (values[middle - 1] + values[middle]) / 2


def load_corpus(path):
    if path.is_dir():
        return [(str(wav), None) for wav in sorted(path.glob("*.wav"))]
    entries = []
    for line in path.read_text(encoding="utf-8").splitlines():
        if not line.strip() or line.lstrip().startswith("#"):
            continue
        wav, _, truth = line.partition("\t")
        wav = wav.strip()
        if not os.path.isabs(wav):
            wav = os.path.join(path.parent, wav)
        entries.append((wav, truth.strip() or None))
    return entries


def unavailable(args, reason):
    native = bool(getattr(args, "native_bin", None))
    payload = {
        "available": False,
        "reason": reason,
        "backend": "native" if native else "python",
        "model": args.model,
        "model_dir": args.model_dir,
    }
    if native:
        payload["native_bin"] = args.native_bin
        payload["model_path"] = args.model_path
    else:
        payload["python"] = args.python
        payload["source"] = args.source
    print(json.dumps(payload, ensure_ascii=False, indent=2))
    return 2


def wait_ready(reader, timeout):
    deadline = time.monotonic() + timeout
    while True:
        remaining = deadline - time.monotonic()
        if remaining <= 0:
            raise TimeoutError("worker did not become ready in time")
        line = reader.read_line(remaining)
        if line is None:
            return None
        line = line.strip()
        if line == "ready" or line.startswith("__ERROR__"):
            return line


def send_request(stream, wav, timeout):
    """Write one request line without ever blocking past the timeout.

    The worker may stop reading stdin while it is busy, so the fd is switched
    to non-blocking and writes are retried only while select reports room: a
    full pipe with an expired deadline becomes a TimeoutError, not a hang.
    """
    data = memoryview((wav + "\n").encode("utf-8"))
    fd = stream.fileno()
    was_blocking = os.get_blocking(fd)
    os.set_blocking(fd, False)
    deadline = time.monotonic() + timeout
    try:
        while data:
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise TimeoutError("sending the request timed out")
            _, ready, _ = select.select([], [fd], [], remaining)
            if not ready:
                raise TimeoutError("sending the request timed out")
            try:
                written = os.write(fd, data[:WRITE_CHUNK])
            except BlockingIOError:
                continue
            except InterruptedError:
                continue
            except BrokenPipeError as error:
                raise RuntimeError("the worker closed its input") from error
            data = data[written:]
    finally:
        os.set_blocking(fd, was_blocking)


def request(reader, stdin, wav, timeout):
    # The worker protocol is one path per line: a line break would smuggle a
    # second path (or truncate the first) and desync every later answer.
    if not wav or "\n" in wav or "\r" in wav:
        raise ValueError("the WAV path must be one non-empty line")
    send_request(stdin, wav, timeout)
    deadline = time.monotonic() + timeout
    while True:
        remaining = deadline - time.monotonic()
        if remaining <= 0:
            raise TimeoutError("transcript timed out")
        line = reader.read_line(remaining)
        if line is None:
            raise EOFError("worker exited during transcription")
        line = line.strip()
        if line.startswith("__ERROR__"):
            raise RuntimeError(line)
        if line:
            return line


def main(argv):
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--python", default="python3", help="interpreter that hosts the worker")
    parser.add_argument("--source", help="directory holding the voice_agent package")
    parser.add_argument("--model", required=True, help="model name passed to the worker")
    parser.add_argument("--model-dir", help="optional local model directory")
    parser.add_argument("--native-bin", help="rally binary to run as the native warm helper")
    parser.add_argument("--model-path", help="explicit ggml model file for --native-bin")
    parser.add_argument("--language", default="auto", choices=["auto", "en", "ar", "fr"])
    parser.add_argument("--threads", type=int, default=4, help="native decoding threads (1..64)")
    parser.add_argument("--corpus", required=True, help="TSV of wav<TAB>truth, or a directory of wavs")
    parser.add_argument("--runs", type=int, default=1, help="warm repetitions per file")
    parser.add_argument("--timeout", type=float, default=60.0, help="seconds per worker write or read step")
    parser.add_argument("--json", help="also write the report to this file")
    args = parser.parse_args(argv)
    args.runs = max(1, args.runs)
    if not math.isfinite(args.timeout) or args.timeout <= 0:
        parser.error("--timeout must be a positive, finite number of seconds")

    corpus = os.path.abspath(os.path.expanduser(args.corpus))
    if not os.path.exists(corpus):
        return unavailable(args, f"corpus not found: {corpus}")
    entries = load_corpus(Path(corpus))
    if not entries:
        return unavailable(args, f"corpus is empty: {corpus}")
    missing = [wav for wav, _ in entries if not os.path.exists(wav)]
    if missing:
        return unavailable(args, f"corpus references missing wav: {missing[0]}")

    native = bool(args.native_bin)
    if native:
        if not args.model_path or not os.path.isfile(args.model_path):
            return unavailable(args, f"native model not found: {args.model_path}")
        native_bin = args.native_bin
        if os.path.sep not in native_bin:
            native_bin = shutil.which(native_bin) or native_bin
        if not os.path.isfile(native_bin) or not os.access(native_bin, os.X_OK):
            return unavailable(args, f"native helper not executable: {args.native_bin}")
        if not 1 <= args.threads <= 64:
            parser.error("--threads must be in 1..=64")
        command = [
            native_bin,
            "--rally-voice-worker",
            args.model,
            os.path.abspath(os.path.expanduser(args.model_path)),
            args.language,
            str(args.threads),
        ]
        environment = dict(os.environ)
        working_dir = None
        python = None
    else:
        python = shutil.which(args.python) if not os.path.sep in args.python else args.python
        if not python or not os.path.exists(python):
            return unavailable(args, f"python not found: {args.python}")
        if args.source and not os.path.isdir(args.source):
            return unavailable(args, f"source directory not found: {args.source}")
        if args.model_dir and not os.path.isdir(args.model_dir):
            return unavailable(args, f"model directory not found: {args.model_dir}")
        command = [python, "-m", "voice_agent.stt_worker", args.model]
        if args.model_dir:
            command.append(args.model_dir)
        environment = dict(os.environ)
        environment.update(OFFLINE_HINTS)
        if args.source:
            environment["PYTHONPATH"] = args.source
        working_dir = os.path.dirname(args.source.rstrip(os.sep)) if args.source else None

    started = time.perf_counter()
    try:
        process = subprocess.Popen(
            command,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=None,
            env=environment,
            cwd=working_dir or None,
            # Unbuffered: the request writer uses raw os.write on the fd, so it
            # must not race a hidden BufferedWriter buffer.
            bufsize=0,
        )
    except OSError as error:
        return unavailable(args, f"cannot start {native_bin if native else python}: {error}")
    cpu_spawn = read_cpu_seconds(process.pid)
    reader = LineReader(process.stdout)

    def stop():
        try:
            process.kill()
        except OSError:
            pass
        try:
            process.wait(timeout=5)
        except subprocess.TimeoutExpired:
            pass

    try:
        ready = wait_ready(reader, args.timeout)
    except (TimeoutError, ValueError) as error:
        stop()
        return unavailable(args, f"worker did not start: {error}")
    cold_start = time.perf_counter() - started
    if ready is None:
        stop()
        return unavailable(args, "worker exited before it was ready (see its stderr)")
    if ready.startswith("__ERROR__"):
        stop()
        return unavailable(args, f"worker failed to start: {ready}")

    status = read_status(process.pid)
    cpu_ready = read_cpu_seconds(process.pid)
    requests = []
    errors = []
    try:
        for wav, truth in entries:
            audio = wav_seconds(wav)
            for run in range(args.runs):
                began = time.perf_counter()
                try:
                    text = request(reader, process.stdin, wav, args.timeout)
                except (TimeoutError, EOFError, RuntimeError, OSError, ValueError) as error:
                    errors.append({"wav": wav, "run": run, "error": str(error)})
                    break
                elapsed = time.perf_counter() - began
                requests.append(
                    {
                        "wav": wav,
                        "run": run,
                        "kind": "first" if len(requests) == 0 else "warm",
                        "seconds": elapsed,
                        "audio_seconds": audio,
                        "real_time_factor": (elapsed / audio) if audio else None,
                        "word_error_rate": word_error_rate(truth, text) if truth else None,
                        "transcript_chars": len(text),
                    }
                )
            if errors:
                break
    finally:
        status_end = read_status(process.pid)
        cpu_end = read_cpu_seconds(process.pid)
        stop()

    warm = [item["seconds"] for item in requests if item["kind"] == "warm"]
    warm_rtf = [item["real_time_factor"] for item in requests if item["real_time_factor"]]
    wers = [item["word_error_rate"] for item in requests if item["word_error_rate"] is not None]
    unavailable_fields = {}
    if None in (cpu_spawn, cpu_ready, cpu_end):
        unavailable_fields["cpu_seconds"] = "process CPU time is not exposed on this platform"
    if "VmHWM" not in status_end:
        unavailable_fields["peak_rss_kb"] = "peak RSS is not exposed on this platform"
    if "VmRSS" not in status:
        unavailable_fields["idle_rss_kb"] = "RSS is not exposed on this platform"
    if not warm_rtf:
        unavailable_fields["real_time_factor"] = "audio duration could not be read"
    if not wers:
        unavailable_fields["word_error_rate"] = "no reference transcript was supplied"
    if not warm:
        unavailable_fields["warm_seconds"] = "only the first request was measured"

    report = {
        "available": True,
        "complete": not errors,
        "backend": "native" if native else "python",
        "native_bin": args.native_bin if native else None,
        "model_path": args.model_path if native else None,
        "python": python,
        "source": args.source,
        "model": args.model,
        "model_dir": args.model_dir,
        "corpus": corpus,
        "files": len(entries),
        "runs": args.runs,
        "worker": {
            "cold_start_seconds": cold_start,
            "idle_rss_kb": status.get("VmRSS"),
            "peak_rss_kb": status_end.get("VmHWM"),
            # Split so the model load is not silently folded into request cost.
            "cpu_startup_seconds": (cpu_ready - cpu_spawn)
            if None not in (cpu_spawn, cpu_ready)
            else None,
            "cpu_requests_seconds": (cpu_end - cpu_ready)
            if None not in (cpu_ready, cpu_end)
            else None,
            "cpu_seconds": (cpu_end - cpu_spawn)
            if None not in (cpu_spawn, cpu_end)
            else None,
        },
        "network": {
            "offline_hints": {} if native else OFFLINE_HINTS,
            "enforced": False,
            "reason": "the native helper performs local inference; this runner adds no sandbox"
            if native
            else "the external worker is not sandboxed by this runner",
        },
        "requests": requests,
        "summary": {
            "warm_seconds_median": median(warm),
            "real_time_factor_median": median(warm_rtf),
            "word_error_rate_mean": (sum(wers) / len(wers)) if wers else None,
        },
        "errors": errors,
        "unavailable_fields": unavailable_fields,
    }
    text = json.dumps(report, ensure_ascii=False, indent=2)
    print(text)
    if args.json:
        with open(args.json, "w", encoding="utf-8") as handle:
            handle.write(text + "\n")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
