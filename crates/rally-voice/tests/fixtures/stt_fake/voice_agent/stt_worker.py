"""A fake warm STT worker for rally-voice integration tests.

The model argument (argv[1]) selects a behaviour; argv[2] is a scratch
directory where the fake records starts and requests. It speaks the real line
protocol -- "ready", one WAV path per request, one answer per line -- but it
never opens audio and never loads a model.
"""
import os
import subprocess
import sys
import time

sys.stdout.reconfigure(encoding="utf-8")
sys.stderr.reconfigure(encoding="utf-8")

model = sys.argv[1] if len(sys.argv) > 1 else "base"
state = sys.argv[2] if len(sys.argv) > 2 else ""
mode = model.split(":", 1)[0]


def record(name, text):
    if not state:
        return
    with open(os.path.join(state, name), "a", encoding="utf-8") as handle:
        handle.write(text + "\n")


def start_count():
    if not state:
        return 0
    try:
        with open(os.path.join(state, "starts"), encoding="utf-8") as handle:
            return sum(1 for _ in handle)
    except FileNotFoundError:
        return 0


first_start = start_count() == 0
record("pids", str(os.getpid()))
record("starts", mode)

if mode == "never_ready":
    time.sleep(3600)
    sys.exit(0)

if mode == "ready_error":
    print("__ERROR__ cannot load model 'missing': set voice.modelDir", flush=True)
    sys.exit(1)

if mode == "eof_before_ready":
    sys.exit(1)

if mode == "long_startup_line":
    print("x" * (64 * 1024), flush=True)
elif mode == "startup_noise":
    print("loading weights from a local model directory", flush=True)
    print("", flush=True)

if mode == "grandchild":
    # Holds stdout and stdin open after the worker is killed, so shutdown must
    # not depend on the descriptors closing. It exits when rally closes its end,
    # and drops a marker first so the test knows it is running.
    subprocess.Popen(
        [
            sys.executable,
            "-c",
            "import os, sys; open(os.path.join(sys.argv[1], 'grandchild'), 'w').close(); sys.stdin.read()",
            state,
        ]
    )

print("ready", flush=True)


def answer(text):
    sys.stdout.write(text + "\n")
    sys.stdout.flush()


for line in sys.stdin:
    request = line.rstrip("\n")
    record("requests", request)
    if mode in ("hang_request", "grandchild"):
        time.sleep(3600)
    elif mode == "hang_once" and first_start:
        time.sleep(3600)
    elif mode == "slow_once" and first_start:
        time.sleep(10)
        answer("late transcript")
    elif mode == "oversize_line":
        sys.stdout.write("x" * (2 * 1024 * 1024))
        sys.stdout.flush()
        time.sleep(3600)
    elif mode == "stderr_flood":
        sys.stderr.write("e" * (2 * 1024 * 1024))
        sys.stderr.flush()
        time.sleep(3600)
    elif mode == "stderr_chatter":
        sys.stderr.write("chatter-marker\n")
        sys.stderr.write("c" * (512 * 1024))
        sys.stderr.flush()
        answer("chatter done")
    elif mode == "eof_once" and first_start:
        sys.exit(0)
    elif mode == "request_error":
        answer("__ERROR__ could not decode this file")
    elif mode == "blank_lines":
        answer("")
        answer("   ")
        answer("bonjour الدارجة mixed café")
    elif mode == "utf8":
        answer("salam 3likoum، الدارجة مزيانة\u2028deuxième ligne — café")
    elif mode == "restart" and first_start:
        answer("first")
        sys.exit(0)
    else:
        answer("echo:" + request)
