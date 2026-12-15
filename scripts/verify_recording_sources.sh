#!/usr/bin/env bash
# Rebuild the recorder from a release source ZIP with a modified FFmpeg.
set -euo pipefail

ARCHIVE="${1:?usage: verify_recording_sources.sh ADBuddy-recording-sources-VERSION.zip}"
WORK_DIR="$(mktemp -d "${TMPDIR:-/tmp}/adbuddy-recording-check.XXXXXX")"
trap 'rm -rf "$WORK_DIR"' EXIT
unzip -q "$ARCHIVE" -d "$WORK_DIR"
set -- "$WORK_DIR"/ADBuddy-recording-sources-*/adbuddy-recording/build_backend.sh
if [[ $# != 1 || ! -f "$1" ]]; then
  echo "Expected one recording source bundle in $ARCHIVE" >&2
  exit 1
fi

# Change the version reported by the linked library without changing its headers.
PATCH="$WORK_DIR/ffmpeg-version.patch"
cat > "$PATCH" <<'PATCH'
--- a/libavutil/version.c
+++ b/libavutil/version.c
@@ -40,5 +40,5 @@
                   "Don't insert new sample/media/picture types in the middle of the list");

-    return LIBAVUTIL_VERSION_INT;
+    return AV_VERSION_INT(99, 88, 77);
 }

PATCH
HELPER="$(bash "$1" "$(uname -m)" "$PATCH")"
VERSION_OUTPUT="$("$HELPER" --version)"
echo "$VERSION_OUTPUT"
if ! grep -Eq 'libavutil: .* / 99\.88\.77$' <<< "$VERSION_OUTPUT"; then
  echo "The rebuilt helper did not report the modified FFmpeg version." >&2
  exit 1
fi
