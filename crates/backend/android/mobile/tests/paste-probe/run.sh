#!/usr/bin/env bash
# On-device regression run for `on_paste` on Android (#2890, see
# src/lib.rs): builds the probe app with the in-repo CLI, installs it on the
# one device `adb` sees (or $ANDROID_SERIAL), and checks:
#
#   1. a PNG copied as a content URI reaches `on_paste` on Ctrl+V, and
#      nothing is typed into the field;
#   2. with a caption beside it, the handler hears the text and the field
#      holds only the caption, not the image's content:// URI.
#
# Ctrl+V is `input keycombination` (API 33+).
#
# Needs: ANDROID_HOME with an NDK and build-tools, and the
# aarch64-linux-android rust target.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
repo="$(cd "$here/../../../../../.." && pwd)"
out="$repo/target/paste-probe"
pkg=io.idealyst.pasteprobe

rm -rf "$out/app"; mkdir -p "$out/app"
cp -R "$here/src" "$out/app/"
sed "s|path = \"../../../../../|path = \"$repo/crates/|" "$here/Cargo.toml" >"$out/app/Cargo.toml"
cargo build -q -p idealyst-cli --manifest-path "$repo/Cargo.toml"
(cd "$out/app" && CARGO_TARGET_DIR="$out/cargo" "$repo/target/debug/idealyst" build --android >"$out/build.log" 2>&1) \
    || { tail -30 "$out/build.log"; exit 1; }
adb install -r "$out/app/dist/android/paste-probe-0.0.1.apk" >/dev/null

failures=0
check() { if [[ "$2" == true ]]; then echo "PASS $1"; else echo "FAIL $1 ($3)"; failures=$((failures + 1)); fi; }
dump() {
    adb shell uiautomator dump /sdcard/paste-probe.xml >/dev/null
    adb shell cat /sdcard/paste-probe.xml | tr '>' '\n'
}
tap_button() {
    local b; b=$(dump | grep "text=\"$1\"" \
        | sed -E 's/.*bounds="\[([0-9]+),([0-9]+)\]\[([0-9]+),([0-9]+)\]".*/\1 \2 \3 \4/')
    [[ -n "$b" ]] || { echo "no \"$1\" button on screen" >&2; return 0; }
    set -- $b
    adb shell input tap $(( ($1 + $3) / 2 )) $(( ($2 + $4) / 2 ))
}

line() { grep -o "text=\"$1[^\"]*\"" <<<"$(dump)" || echo "no $1 text"; }
focus_field() {
    local b; b=$(dump | grep 'class="android.widget.EditText"' \
        | sed -E 's/.*bounds="\[([0-9]+),([0-9]+)\]\[([0-9]+),([0-9]+)\]".*/\1 \2 \3 \4/')
    [[ -n "$b" ]] || { echo "no field on screen" >&2; return 0; }
    set -- $b
    adb shell input tap $(( ($1 + $3) / 2 )) $(( ($2 + $4) / 2 ))
}
paste() { adb shell input keycombination KEYCODE_CTRL_LEFT KEYCODE_V; }

adb shell am force-stop "$pkg"
adb shell am start -n "$pkg/.MainActivity" >/dev/null
sleep 4

tap_button "Copy image"
sleep 1
focus_field
sleep 1
paste
sleep 2
got=$(line "pasted: ")
check "a copied PNG reaches on_paste" \
    "$([[ "$got" =~ ^text=\"pasted:\ probe.*\.png\ image/png\ 70\ text=false\"$ ]] && echo true || echo false)" "$got"
got=$(line "value: ")
check "nothing is typed for an image alone" \
    "$([[ "$got" == 'text="value: []"' ]] && echo true || echo false)" "$got"

tap_button "Copy image + caption"
sleep 1
focus_field
sleep 1
paste
sleep 2
got=$(line "pasted: ")
check "the handler hears the caption beside the image" \
    "$([[ "$got" == *"text=true\"" ]] && echo true || echo false)" "$got"
got=$(line "value: ")
check "the field holds the caption, not the image's URI" \
    "$([[ "$got" == 'text="value: [caption]"' ]] && echo true || echo false)" "$got"

adb shell am force-stop "$pkg"
[[ $failures == 0 ]] && echo "all checks passed" || { echo "$failures check(s) failed"; exit 1; }
