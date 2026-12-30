#!/usr/bin/env bash
# Windows only: copy the Microsoft Visual C++ runtime of the installed Visual Studio to
# src-tauri/binaries/vcruntime/. The installer puts it next to karlsend.exe, which crashes with the
# outdated MSVCP140.dll found on some computers.
set -euo pipefail

cd "$(dirname "$0")/.."
DEST="src-tauri/binaries/vcruntime"
VSWHERE="/c/Program Files (x86)/Microsoft Visual Studio/Installer/vswhere.exe"
VS="$(cygpath -u "$("$VSWHERE" -latest -products '*' -property installationPath | tr -d '\r')")"
# The newest version if there are several
CRT="$(ls -d "$VS"/VC/Redist/MSVC/*/x64/Microsoft.VC*.CRT | sort -V | tail -n1)"
mkdir -p "$DEST"
for f in msvcp140 msvcp140_1 vcruntime140 vcruntime140_1; do
  cp "$CRT/$f.dll" "$DEST/"
done
echo "Visual C++ runtime copied from $CRT"
