#!/usr/bin/env bash
# Verify a Rally AppImage actually bundles the GStreamer plugins WebKitGTK
# dlopens for HTML5/MSE playback (YouTube et al.). linuxdeploy cannot see
# those runtime plugins: without bundleMediaFramework + the plugin
# packages on the build host, the AppImage ships GStreamer core with zero
# plugins and every <video> fails ("GStreamer element appsink not found").
#
# Usage: verify-appimage-media.sh <file.AppImage>
set -euo pipefail

appimage="${1:?usage: verify-appimage-media.sh <file.AppImage>}"
[ -f "$appimage" ] || { echo "error: no such AppImage: $appimage" >&2; exit 1; }
appimage="$(cd "$(dirname "$appimage")" && pwd)/$(basename "$appimage")"

work="$(mktemp -d "${TMPDIR:-/tmp}/rally-appimage-media.XXXXXX")"
trap 'rm -rf "$work"' EXIT
(cd "$work" && "$appimage" --appimage-extract >/dev/null)
appdir="$work/squashfs-root"
[ -d "$appdir" ] || { echo "error: AppImage extraction produced no squashfs-root" >&2; exit 1; }

plugin_dir=""
best=0
while IFS= read -r dir; do
  [ -n "$dir" ] || continue
  n="$(find "$dir" -maxdepth 1 -name 'libgst*.so' | wc -l)"
  if [ "$n" -gt "$best" ]; then best="$n"; plugin_dir="$dir"; fi
done <<EOF
$(find "$appdir" -type d -path '*gstreamer-1.0')
EOF
if [ -z "$plugin_dir" ]; then
  echo "error: AppImage bundles no gstreamer-1.0 plugin directory; YouTube/video playback will fail" >&2
  exit 1
fi
count="$(find "$plugin_dir" -maxdepth 1 -name 'libgst*.so' | wc -l)"
echo "bundled GStreamer plugins: $count in ${plugin_dir#"$appdir"/}"
[ "$count" -gt 0 ] || { echo "error: GStreamer plugin directory is empty" >&2; exit 1; }

# Elements WebKitGTK's MSE/playback pipelines need for YouTube:
# appsink/autoaudiosink (sink), avdec_h264/avdec_aac (libav),
# opusparse/vp9dec + demuxers (bad/base/good).
required="appsink autoaudiosink avdec_h264 avdec_aac opusparse opusdec vp9dec qtdemux matroskademux videoconvert audioconvert"
# Prefer a gst-inspect bundled in the AppImage: a host gst-inspect from a
# different GStreamer version (e.g. Arch 1.28 vs bundled 1.20) cannot load
# the bundled plugins and would report every element missing.
gst_inspect=""
if [ -x "$appdir/usr/bin/gst-inspect-1.0" ]; then
  gst_inspect="$appdir/usr/bin/gst-inspect-1.0"
elif command -v gst-inspect-1.0 >/dev/null 2>&1; then
  gst_inspect="gst-inspect-1.0"
fi
# Likewise point the plugin scanner at the bundled one when present.
gst_scanner="$(find "$appdir" -name 'gst-plugin-scanner' -type f -perm -u+x | head -n 1)"
if [ -n "$gst_inspect" ]; then
  lib_dir="$(dirname "$plugin_dir")"
  scanner_env=()
  [ -n "$gst_scanner" ] && scanner_env=("GST_PLUGIN_SCANNER=$gst_scanner")
  for element in $required; do
    if ! env GST_PLUGIN_SYSTEM_PATH_1_0="$plugin_dir" \
         GST_PLUGIN_PATH_1_0= GST_PLUGIN_PATH= \
         "${scanner_env[@]}" \
         GST_REGISTRY="$work/registry.bin" \
         LD_LIBRARY_PATH="$lib_dir:$appdir/usr/lib" \
         "$gst_inspect" "$element" >/dev/null 2>&1; then
      echo "error: bundled GStreamer cannot load required element: $element" >&2
      exit 1
    fi
    echo "ok: $element"
  done
else
  echo "warning: gst-inspect-1.0 not on build host; checked plugin files only" >&2
  for plugin in libgstapp libgstautodetect libgstlibav libgstaudioparsers libgstvpx libgstisomp4 libgstmatroska libgstopus libgstvideoconvert libgstaudioconvert; do
    ls "$plugin_dir/$plugin"*.so >/dev/null 2>&1 || {
      echo "error: missing bundled plugin file: $plugin" >&2; exit 1; }
    echo "ok: $plugin"
  done
fi
echo "AppImage media framework verified."
