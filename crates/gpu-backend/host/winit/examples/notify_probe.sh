#!/bin/sh
# Run examples/notify_probe.rs once, as a bundled macOS app, and print what
# it logged: bundle id, permission status, authorize(), the notification
# center's delegate, notify().
#
#   sh crates/gpu-backend/host/winit/examples/notify_probe.sh [linker|adhoc|signed] [bundle-id]
#
# `linker` (the default) keeps only the ad-hoc signature the Rust linker
# puts on the binary, which is what a hand-made bundle has. `adhoc` signs
# the bundle ad hoc (`codesign --sign -`), which seals its Info.plist.
# `signed` signs it with the first Apple Development identity, as
# `idealyst run --macos` does for an AppKit app.
#
# The first run of a bundle id shows the OS's notification prompt; answer
# it. A run pops a small window for a few seconds. Run from the repo root.
set -eu
mode=${1:-linker}
ident=${2:-io.idealyst.notifyprobe}
root=$(pwd)
out=${CARGO_TARGET_DIR:-$root/target}/notify-probe
app="$out/NotifyProbe.app"

cargo build -p host-winit --example notify_probe
bin=${CARGO_TARGET_DIR:-$root/target}/debug/examples/notify_probe

rm -rf "$app"
mkdir -p "$app/Contents/MacOS"
cp "$bin" "$app/Contents/MacOS/notify_probe"
cat > "$app/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>NotifyProbe</string>
  <key>CFBundleIdentifier</key><string>$ident</string>
  <key>CFBundleExecutable</key><string>notify_probe</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>0.1.0</string>
  <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
EOF

if [ "$mode" = adhoc ]; then
  codesign --force --deep --sign - "$app"
elif [ "$mode" = signed ]; then
  id=$(security find-identity -v -p codesigning | awk '/Apple Development/ { print $2; exit }')
  [ -n "$id" ] || { echo "no Apple Development identity in the keychain" >&2; exit 1; }
  codesign --force --deep --sign "$id" "$app"
fi
codesign -dv "$app" 2>&1 | grep -E '^(Identifier|Signature|Info.plist)=' || true

log="$out/probe.log"
: > "$log"
open -W -n --stderr "$log" "$app"
cat "$log"
