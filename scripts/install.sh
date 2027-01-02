#!/bin/bash
# Installs Pica, or brings it up to date:
#
#   curl -fsSL https://raw.githubusercontent.com/zz85/pica/main/scripts/install.sh | bash
#
# On a Mac, it goes to /Applications, or to the Applications of your home folder if you
# can't change that one. On Linux, it goes to ~/.local/opt, with what it takes to start
# it from a terminal and the menu of your desktop. PICA_FOLDER=<folder> before "bash"
# chooses another.
set -euo pipefail

fail() {
  echo "$1" >&2
  exit 1
}

download() {
  echo "Downloading Pica…"
  curl -fL --progress-bar --proto '=https' --proto-redir '=https' "$1" -o "$2" ||
    fail "Can't download $1"
}

name_of() {
  /usr/libexec/PlistBuddy -c "Print :$2" "$1/Contents/Info.plist" 2>/dev/null || true
}

for_mac() {
  [ "$(sysctl -n hw.optional.arm64 2>/dev/null)" = 1 ] || fail "Pica needs a Mac with Apple silicon."
  [ "$(sw_vers -productVersion | cut -d. -f1)" -ge 15 ] || fail "Pica needs macOS 15 or later."

  local folder=${PICA_FOLDER:-/Applications}
  if [ -z "${PICA_FOLDER:-}" ] && [ ! -w "$folder" ]; then
    folder=$HOME/Applications
  fi
  mkdir -p "$folder"
  local app=$folder/Pica.app
  if [ -e "$app" ] && [ "$(name_of "$app" CFBundleIdentifier)" != "$id" ]; then
    fail "There's another app called Pica in $folder. Choose a folder with PICA_FOLDER=<folder>."
  fi

  # On the same disk, so that the new one takes the place of the old one at once.
  work=$(mktemp -d "$folder/.pica-XXXXXX")
  trap 'rm -rf "$work"' EXIT
  download "$from/Pica.zip" "$work/Pica.zip"
  ditto -x -k "$work/Pica.zip" "$work/new"
  codesign --verify --strict "$work/new/Pica.app" || fail "The download is damaged. Try it again."
  [ "$(name_of "$work/new/Pica.app" CFBundleIdentifier)" = "$id" ] || fail "That's not Pica."

  if [ -e "$app" ]; then
    mv "$app" "$work/old"
  fi
  if ! mv "$work/new/Pica.app" "$app"; then
    [ ! -e "$work/old" ] || mv "$work/old" "$app"
    fail "Can't write to $folder."
  fi
  echo "Pica $(name_of "$app" CFBundleShortVersionString) is in $folder."
  if pgrep -qf "^$app/Contents/MacOS/pica"; then
    echo "The one that's open is still the old one. Quit it and open Pica again."
  else
    echo "Open it with: open \"$app\""
  fi
}

for_linux() {
  [ "$(uname -m)" = x86_64 ] || fail "Pica needs a computer with an Intel or AMD processor."

  local folder=${PICA_FOLDER:-$HOME/.local/opt}
  local programs=$HOME/.local/bin
  local menu=${XDG_DATA_HOME:-$HOME/.local/share}/applications
  mkdir -p "$folder" "$programs" "$menu"
  local pica=$folder/pica
  if [ -e "$pica" ] && [ ! -e "$pica/$id.desktop" ]; then
    fail "There's something else called pica in $folder. Choose a folder with PICA_FOLDER=<folder>."
  fi
  local link=$programs/pica
  if [ -e "$link" ] && [ ! -e "$(dirname "$(readlink -f "$link")")/$id.desktop" ]; then
    fail "There's another program called pica in $programs."
  fi

  work=$(mktemp -d "$folder/.pica-XXXXXX")
  trap 'rm -rf "$work"' EXIT
  download "$from/Pica-linux-x86_64.tar.gz" "$work/pica.tar.gz"
  mkdir "$work/new"
  tar -C "$work/new" -xzf "$work/pica.tar.gz" || fail "The download is damaged. Try it again."
  [ -e "$work/new/pica/$id.desktop" ] || fail "That's not Pica."
  # It doesn't start on a system that's too old, or without a library that it needs.
  local missing
  missing=$(ldd "$work/new/pica/pica" 2>&1 | grep "not found" | sort -u || true)
  [ -z "$missing" ] || fail "This system doesn't have what Pica needs:
$missing"

  if [ -e "$pica" ]; then
    mv "$pica" "$work/old"
  fi
  if ! mv "$work/new/pica" "$pica"; then
    [ ! -e "$work/old" ] || mv "$work/old" "$pica"
    fail "Can't write to $folder."
  fi
  ln -sfn "$pica/pica" "$link"
  sed "s|^Exec=.*|Exec=\"$pica/pica\"|" "$pica/$id.desktop" > "$menu/$id.desktop"
  echo "Pica is in $pica. Open it from your desktop's menu, or with: $link"
  if ! ldconfig -p 2>/dev/null | grep -q "libheif\.so\.1"; then
    echo "To see HEIC and AVIF photos, install libheif with its decoders. On Ubuntu and Debian:"
    echo "  sudo apt install libheif1 libheif-plugin-libde265 libheif-plugin-aomdec"
  fi
  if ! ldconfig -p 2>/dev/null | grep -q "libgstapp-1\.0\.so\.0"; then
    echo "For videos and music, install GStreamer with its plugins. On Ubuntu and Debian:"
    echo "  sudo apt install gstreamer1.0-plugins-base gstreamer1.0-plugins-good \\"
    echo "    gstreamer1.0-plugins-bad gstreamer1.0-plugins-ugly gstreamer1.0-libav"
  fi
}

# All of it is read before any of it runs, even if the connection breaks.
main() {
  from=https://github.com/zz85/pica/releases/latest/download
  id=io.github.zz85.pica

  case $(uname -s) in
  Darwin) for_mac ;;
  Linux) for_linux ;;
  *) fail "This is for Macs and Linux. For Windows, get $from/Pica-windows-x86_64.zip" ;;
  esac
}

main
