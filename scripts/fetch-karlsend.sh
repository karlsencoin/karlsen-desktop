#!/usr/bin/env bash
# Place a karlsend binary where Tauri expects the sidecar:
#   src-tauri/binaries/karlsend-<target-triple>[.exe]
#
# Usage:
#   scripts/fetch-karlsend.sh /path/to/karlsend            # use a local build
#   KARLSEND_URL=https://.../karlsend.zip KARLSEND_SHA256=<hex> scripts/fetch-karlsend.sh   # a release archive
set -euo pipefail

cd "$(dirname "$0")/.."
TRIPLE="$(rustc -vV | sed -n 's/^host: //p')"
EXT=""
[[ "$TRIPLE" == *windows* ]] && EXT=".exe"
DEST="src-tauri/binaries/karlsend-${TRIPLE}${EXT}"
mkdir -p src-tauri/binaries

if [[ $# -ge 1 ]]; then
  cp "$1" "$DEST"
elif [[ -n "${KARLSEND_URL:-}" ]]; then
  # A download is never used unchecked
  [[ "${KARLSEND_SHA256:-}" =~ ^[0-9a-f]{64}$ ]] || { echo "Set KARLSEND_SHA256 to the SHA-256 of the archive." >&2; exit 1; }
  TMP="$(mktemp -d)"
  trap 'rm -rf "$TMP"' EXIT
  curl -fsSL "$KARLSEND_URL" -o "$TMP/pkg"
  actual="$(sha256sum "$TMP/pkg" | cut -d' ' -f1)"
  if [[ "$actual" != "$KARLSEND_SHA256" ]]; then
    echo "REFUSED: $KARLSEND_URL has SHA-256 $actual, expected $KARLSEND_SHA256" >&2
    exit 1
  fi
  case "$KARLSEND_URL" in
    *.zip)
      mkdir -p "$TMP/x"
      if command -v unzip >/dev/null; then
        unzip -q "$TMP/pkg" -d "$TMP/x"
      else
        # Git Bash on Windows has no unzip; the tar.exe of Windows opens zip archives
        "$(cygpath -S)/tar.exe" -xf "$(cygpath -w "$TMP/pkg")" -C "$(cygpath -w "$TMP/x")"
      fi ;;
    *.tar.gz|*.tgz) mkdir -p "$TMP/x" && tar -xzf "$TMP/pkg" -C "$TMP/x" ;;
    *) mkdir -p "$TMP/x" && mv "$TMP/pkg" "$TMP/x/karlsend${EXT}" ;;
  esac
  BIN="$(find "$TMP/x" -type f -name "karlsend${EXT}" | head -n1)"
  [[ -n "$BIN" ]] || { echo "karlsend${EXT} not found in archive" >&2; exit 1; }
  cp "$BIN" "$DEST"
else
  echo "Give a local karlsend path or set KARLSEND_URL (a rusty-karlsen release archive)." >&2
  exit 1
fi

chmod +x "$DEST"
echo "sidecar ready: $DEST"
"$DEST" --version || true
