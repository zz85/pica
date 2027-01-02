#!/bin/bash
# Makes the download for Linux or Windows out of a build, which is a folder with
# everything in it:
#
#   scripts/package.sh linux <program> <folder> <build number>
#   scripts/package.sh windows <program> <folder> <build number> <vcpkg's folder with libheif>
#
# Pica only replaces itself if it has a build number, which GitHub gives it. With 0, what
# somebody builds by hand stays as it is.
#
# libheif and libde265 are under the LGPL, and that's why they stay files of their own
# that anybody can replace. On Linux, they come from the system. x265 is under the GPL, and
# never comes along.
set -euo pipefail

system=$1 program=$2 folder=$3 build=${4:-0} libraries=${5:-}
root=$(cd "$(dirname "$0")/.." && pwd)
mkdir -p "$folder"

# Crates have the version of the workspace.
version=$(sed -n 's/^version = "\(.*\)"/\1/p' "$root/Cargo.toml" | head -1)
# What Pica says about itself, for the one that comes after it.
describe() {
  printf '{"id": "io.github.zz85.pica", "version": "%s", "build": "%s"}\n' \
    "$version" "$build" > "$1/about.json"
}

case $system in
linux)
  pica=$folder/pica
  rm -rf "$pica"
  mkdir "$pica"
  cp "$program" "$pica/pica"
  strip --strip-debug "$pica/pica"
  describe "$pica"
  python3 "$root/scripts/licenses.py" "$pica/Licenses.txt" x86_64-unknown-linux-gnu
  cp "$root/scripts/io.github.zz85.pica.policy" "$pica/"
  cat > "$pica/io.github.zz85.pica.desktop" <<DESKTOP
[Desktop Entry]
Type=Application
Name=Pica
Comment=Browse and edit photos
Exec=pica
Terminal=false
Categories=Graphics;Photography;Viewer;
StartupWMClass=io.github.zz85.pica
DESKTOP
  tar -C "$folder" --owner=0 --group=0 -czf "$folder/pica.tar.gz" pica
  tar -tzf "$folder/pica.tar.gz"
  ;;
windows)
  pica=$folder/Pica
  rm -rf "$pica"
  mkdir "$pica"
  cp "$program" "$pica/pica.exe"
  describe "$pica"
  parts=(libheif libde265 aom kvazaar) terms=()
  for part in "${parts[@]}"; do
    terms+=("$part=$libraries/share/$part/copyright")
  done
  if [ -e "$libraries/share/x265" ]; then
    echo "x265 mustn't come along" >&2
    exit 1
  fi
  cp "$libraries"/bin/*.dll "$pica/"
  # What Microsoft's compiler needs everywhere, and lets everybody pass on. Not every
  # computer has it.
  studio=$("$(cygpath "$PROGRAMFILES (x86)")/Microsoft Visual Studio/Installer/vswhere.exe" \
    -latest -products '*' -property installationPath)
  runtime=$(find "$(cygpath "$studio")/VC/Redist/MSVC" -ipath '*/x64/Microsoft.VC*.CRT' | sort | tail -1)
  for file in "$pica"/*.exe "$pica"/*.dll; do
    objdump -p "$file" | sed -n 's/^.*DLL Name: //p'
  done | tr '[:upper:]' '[:lower:]' | grep -E '^(vcruntime|msvcp|concrt|vcomp)' | sort -u |
    while read -r name; do cp "$runtime/$name" "$pica/"; done
  python "$root/scripts/licenses.py" "$pica/Licenses.txt" x86_64-pc-windows-msvc "${terms[@]}"
  (cd "$folder" && rm -f pica.zip && python -m zipfile -c pica.zip Pica)
  python -m zipfile -l "$folder/pica.zip"
  ;;
*)
  echo "$system isn't linux or windows. For a Mac, it's scripts/bundle.sh." >&2
  exit 2
  ;;
esac
