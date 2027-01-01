#!/bin/bash
# Makes Pica.app out of a build: scripts/bundle.sh <program> <folder> [<build number>]
#
# Its signature only says that nothing was changed since, and not who made it. So
# macOS doesn't open one that a browser has downloaded until you allow it.
#
# Releases have a build number. One without, which is 0, is yours: it never replaces
# itself with a newer one.
set -euo pipefail

program=$1
app=$2/Pica.app
number=${3:-0}
root=$(cd "$(dirname "$0")/.." && pwd)
version=$(sed -n 's/^version = "\(.*\)"$/\1/p' "$root/Cargo.toml" | head -1)

rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
"$root/scripts/licenses.py" "$app/Contents/Resources/Licenses.txt"
cp "$program" "$app/Contents/MacOS/pica"
strip -S "$app/Contents/MacOS/pica"
# Rating photos takes macOS 15.
cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>CFBundleName</key><string>Pica</string>
	<key>CFBundleIdentifier</key><string>io.github.zz85.pica</string>
	<key>CFBundleExecutable</key><string>pica</string>
	<key>CFBundlePackageType</key><string>APPL</string>
	<key>CFBundleShortVersionString</key><string>$version</string>
	<key>CFBundleVersion</key><string>$number</string>
	<key>LSApplicationCategoryType</key><string>public.app-category.photography</string>
	<key>LSMinimumSystemVersion</key><string>15.0</string>
	<key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
PLIST
codesign --force --sign - "$app"
codesign --verify --strict "$app"
echo "$app, version $version ($number)"
