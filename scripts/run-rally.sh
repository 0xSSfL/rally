#!/usr/bin/env bash
# Launcher for the private main test package produced by
# .github/workflows/package-main.yml.
#
# Usage:
#   ./run-rally.sh [workspace]
#
# The workspace defaults to the current directory. The script verifies the
# package checksums, ensures the shared background service (the same server,
# auth and projects the TUI uses, registered in
# ~/.local/state/rally/service.json), then opens the packaged desktop GUI,
# which discovers that registration itself. The shared service keeps
# running after the GUI closes. Only if the service cannot start does the
# script fall back to a private `rally serve` on a free loopback port with
# a fresh password, stopped when the GUI closes.
#
# Environment overrides (mainly for tests):
#   RALLY_BIN              path to the rally binary
#   RALLY_APPIMAGE         path to the desktop AppImage
#   RALLY_SKIP_CHECKSUM=1  skip SHA256SUMS verification

set -euo pipefail

if [ "$#" -gt 1 ]; then
  echo "usage: $0 [workspace]" >&2
  exit 2
fi

script_dir="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
workspace="${1:-$PWD}"

if [ ! -d "$workspace" ]; then
  echo "error: workspace is not a directory: $workspace" >&2
  exit 1
fi
workspace="$(cd -- "$workspace" && pwd)"

rally_bin="${RALLY_BIN:-$script_dir/rally}"
appimage="${RALLY_APPIMAGE:-$script_dir/rally-desktop.AppImage}"
# Canonicalize overrides before serve is exec'd from the workspace directory:
# a relative override is relative to the caller's cwd, not the workspace.
case "$rally_bin" in /*) ;; *) rally_bin="$PWD/$rally_bin" ;; esac
case "$appimage" in /*) ;; *) appimage="$PWD/$appimage" ;; esac

for file in "$rally_bin" "$appimage"; do
  if [ ! -f "$file" ]; then
    echo "error: package file is missing: $file" >&2
    echo "Download and unzip the complete rally-main-<sha> artifact, then run ./run-rally.sh from inside it." >&2
    exit 1
  fi
done

# Verify before chmod: permissions do not affect hashes, and a corrupted or
# mixed-version package should fail before anything is executed. Missing
# checksums fail closed: a partial extraction must not launch unverified
# binaries. Explicit executable overrides are outside the package checksum
# contract, so they skip verification loudly instead of pretending to cover
# different files.
if [ "${RALLY_SKIP_CHECKSUM:-}" = "1" ]; then
  echo "warning: RALLY_SKIP_CHECKSUM=1; package checksum verification skipped" >&2
elif [ -n "${RALLY_BIN:-}" ] || [ -n "${RALLY_APPIMAGE:-}" ]; then
  echo "warning: RALLY_BIN/RALLY_APPIMAGE override set; checksum verification skipped only for overridden executables" >&2
  # Still verify every non-overridden packaged file, fail-closed: if a
  # packaged binary will run but checksums cannot be verified, refuse.
  checks=""
  [ -z "${RALLY_BIN:-}" ] && checks="$checks rally"
  [ -z "${RALLY_APPIMAGE:-}" ] && checks="$checks rally-desktop.AppImage"
  if [ -n "$checks" ]; then
    if [ ! -f "$script_dir/SHA256SUMS" ]; then
      echo "error: SHA256SUMS is missing; refusing to launch an unverified packaged binary" >&2
      exit 1
    fi
    if ! command -v sha256sum >/dev/null 2>&1; then
      echo "error: sha256sum not found; refusing to launch an unverified packaged binary" >&2
      exit 1
    fi
    for name in $checks run-rally.sh; do
      grep -E "  ${name}\$" "$script_dir/SHA256SUMS" | (cd "$script_dir" && sha256sum -c -)
    done
  fi
elif [ ! -f "$script_dir/SHA256SUMS" ]; then
  echo "error: SHA256SUMS is missing; refusing to launch an unverified package" >&2
  echo "Download and unzip the complete rally-main-<sha> artifact, or set RALLY_SKIP_CHECKSUM=1 to override." >&2
  exit 1
elif ! command -v sha256sum >/dev/null 2>&1; then
  echo "error: sha256sum not found; refusing to launch an unverified package" >&2
  echo "Install coreutils, or set RALLY_SKIP_CHECKSUM=1 to override." >&2
  exit 1
else
  echo "Verifying package checksums..."
  (cd "$script_dir" && sha256sum -c SHA256SUMS)
fi

# Browser-downloaded artifact zips do not always preserve executable bits.
chmod +x "$rally_bin" "$appimage"

# Shared background service first: GUI and TUI must see the same server,
# auth and projects. `rally service start` ensures the managed service
# (starting it if needed) and prints its URL; the GUI reads the service
# registration for the port and password, so no RALLY_SERVER_URL is set.
shared_url=""
service_log="$(mktemp "${TMPDIR:-/tmp}/rally-package-service.XXXXXX.log")"
if shared_url="$(cd "$workspace" && "$rally_bin" service start 2>"$service_log")" \
  && [ -n "$shared_url" ]; then
  rm -f "$service_log"
  echo "Rally server (shared with the TUI): $shared_url"
  echo "note: the shared service keeps its own projects; workspace argument ($workspace) does not scope it. Pick the project in the GUI sidebar." >&2
  echo "Opening Rally desktop GUI..."
  gui_log="$(mktemp "${TMPDIR:-/tmp}/rally-package-gui.XXXXXX.log")"
  gui_started=$SECONDS
  set +e
  env -u RALLY_SERVER_URL "$appimage" >"$gui_log" 2>&1
  gui_status=$?
  set -e
  gui_elapsed=$((SECONDS - gui_started))
  cat "$gui_log" >&2
  if [ "$gui_status" -ne 0 ] \
    && [ "$gui_elapsed" -le 30 ] \
    && [ -z "${APPIMAGE_EXTRACT_AND_RUN:-}" ] \
    && grep -Eqi 'libfuse|fusermount|AppImages require FUSE|Cannot mount AppImage|fuse: device not found|dlopen.*libfuse' "$gui_log"; then
    echo "AppImage could not mount; retrying with APPIMAGE_EXTRACT_AND_RUN=1..." >&2
    set +e
    APPIMAGE_EXTRACT_AND_RUN=1 env -u RALLY_SERVER_URL "$appimage" >"$gui_log" 2>&1
    gui_status=$?
    cat "$gui_log" >&2
    set -e
  fi
  rm -f "$gui_log"
  exit "$gui_status"
fi
echo "warning: shared background service unavailable; falling back to a private server" >&2
cat "$service_log" >&2
rm -f "$service_log"

password="$(od -An -N24 -tx1 /dev/urandom | tr -d ' \n')"
if [ "${#password}" -lt 32 ]; then
  echo "error: could not generate a server password" >&2
  exit 1
fi

serve_log="$(mktemp "${TMPDIR:-/tmp}/rally-package-serve.XXXXXX.log")"
gui_log="$(mktemp "${TMPDIR:-/tmp}/rally-package-gui.XXXXXX.log")"
serve_pid=""

cleanup() {
  if [ -n "$serve_pid" ] && kill -0 "$serve_pid" 2>/dev/null; then
    kill "$serve_pid" 2>/dev/null || true
    for _ in $(seq 1 130); do
      kill -0 "$serve_pid" 2>/dev/null || break
      sleep 0.1
    done
    if kill -0 "$serve_pid" 2>/dev/null; then
      kill -9 "$serve_pid" 2>/dev/null || true
    fi
    wait "$serve_pid" 2>/dev/null || true
  fi
  rm -f "$serve_log" "$gui_log"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

echo "Starting Rally server for workspace: $workspace"
(
  cd "$workspace"
  # `rally serve` resolves PASSWORD before SERVER_PASSWORD, and RALLY_* before
  # OPENCODE_*. Remove inherited password variables so the generated password
  # below is the only one serve can choose; otherwise the GUI URL would carry
  # a different password and auth would fail against a healthy server.
  unset RALLY_PASSWORD OPENCODE_PASSWORD OPENCODE_SERVER_PASSWORD
  RALLY_SERVER_PASSWORD="$password" exec "$rally_bin" serve --hostname 127.0.0.1 --port 0
) >"$serve_log" 2>&1 &
serve_pid=$!

server_url=""
for _ in $(seq 1 300); do
  if ! kill -0 "$serve_pid" 2>/dev/null; then
    echo "error: rally serve exited before it was ready" >&2
    cat "$serve_log" >&2
    exit 1
  fi
  server_url="$(sed -n 's/^server listening on //p' "$serve_log" | tail -n 1)"
  if [ -n "$server_url" ]; then
    break
  fi
  sleep 0.1
done

if [ -z "$server_url" ]; then
  echo "error: rally serve did not report a listening URL within 30 seconds" >&2
  cat "$serve_log" >&2
  exit 1
fi

case "$server_url" in
  http://127.0.0.1:*)
    gui_server_url="http://opencode:${password}@${server_url#http://}"
    ;;
  *)
    echo "error: rally serve reported an unexpected URL: $server_url" >&2
    cat "$serve_log" >&2
    exit 1
    ;;
esac

echo "Rally server: $server_url"
echo "Opening Rally desktop GUI..."

gui_started=$SECONDS
set +e
RALLY_SERVER_URL="$gui_server_url" "$appimage" >"$gui_log" 2>&1
gui_status=$?
set -e
gui_elapsed=$((SECONDS - gui_started))
sed "s/${password}/<redacted>/g" "$gui_log" >&2

# Arch systems without a working FUSE setup cannot mount an AppImage. Retry
# once with extract-and-run only for an immediate failure with a real FUSE /
# AppImage mount signature. A later GUI crash whose log merely mentions
# "mount" must not unexpectedly reopen the GUI.
if [ "$gui_status" -ne 0 ] \
  && [ "$gui_elapsed" -le 30 ] \
  && [ -z "${APPIMAGE_EXTRACT_AND_RUN:-}" ] \
  && grep -Eqi 'libfuse|fusermount|AppImages require FUSE|Cannot mount AppImage|fuse: device not found|dlopen.*libfuse' "$gui_log"; then
  echo "AppImage could not mount; retrying with APPIMAGE_EXTRACT_AND_RUN=1..." >&2
  set +e
  APPIMAGE_EXTRACT_AND_RUN=1 RALLY_SERVER_URL="$gui_server_url" "$appimage" >"$gui_log" 2>&1
  gui_status=$?
  sed "s/${password}/<redacted>/g" "$gui_log" >&2
  set -e
fi

if [ "$gui_status" -ne 0 ]; then
  echo "error: Rally desktop GUI exited with status $gui_status" >&2
  echo "Server log:" >&2
  cat "$serve_log" >&2
fi

exit "$gui_status"
