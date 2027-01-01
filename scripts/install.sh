#!/bin/bash
# Installs Pica, or brings it up to date:
#
#   curl -fsSL https://raw.githubusercontent.com/zz85/pica/main/scripts/install.sh | bash
#
# It goes to /Applications, or to the Applications of your home folder if you can't
# change that one. PICA_FOLDER=<folder> before "bash" chooses another.
set -euo pipefail

fail() {
  echo "$1" >&2
  exit 1
}

name_of() {
  /usr/libexec/PlistBuddy -c "Print :$2" "$1/Contents/Info.plist" 2>/dev/null || true
}

# All of it is read before any of it runs, even if the connection breaks.
main() {
  local zip=https://github.com/zz85/pica/releases/latest/download/Pica.zip
  local id=io.github.zz85.pica

  [ "$(uname -s)" = Darwin ] || fail "Pica only runs on a Mac."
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
  echo "Downloading Pica…"
  curl -fL --progress-bar --proto '=https' --proto-redir '=https' "$zip" -o "$work/Pica.zip" ||
    fail "Can't download $zip"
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

main
