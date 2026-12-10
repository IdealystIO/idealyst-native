#!/usr/bin/env bash
# On-device regression run for where an Android text field's caret lands
# after the app writes its value (see src/lib.rs): builds the probe app with
# the in-repo CLI, installs it on the one device `adb` sees (or
# $ANDROID_SERIAL), and checks:
#
#   1. an autofocused field mounted on existing text types after that text;
#   2. a value the app writes into a focused field puts the caret after it.
#
# Needs: ANDROID_HOME with an NDK and build-tools, and the
# aarch64-linux-android rust target.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
repo="$(cd "$here/../../../../../.." && pwd)"
out="$repo/target/text-caret-probe"
pkg=io.idealyst.textcaret

rm -rf "$out/app"; mkdir -p "$out/app"
cp -R "$here/src" "$out/app/"
sed "s|path = \"../../../../../|path = \"$repo/crates/|" "$here/Cargo.toml" >"$out/app/Cargo.toml"
cargo build -q -p idealyst-cli --manifest-path "$repo/Cargo.toml"
(cd "$out/app" && CARGO_TARGET_DIR="$out/cargo" "$repo/target/debug/idealyst" build --android >"$out/build.log" 2>&1) \
    || { tail -30 "$out/build.log"; exit 1; }
adb install -r "$out/app/dist/android/text-caret-probe-0.0.1.apk" >/dev/null

failures=0
check() { if [[ "$2" == true ]]; then echo "PASS $1"; else echo "FAIL $1 ($3)"; failures=$((failures + 1)); fi; }
dump() {
    adb shell uiautomator dump /sdcard/text-caret.xml >/dev/null
    adb shell cat /sdcard/text-caret.xml | tr '>' '\n'
}
tap_button() {
    local b; b=$(dump | grep "text=\"$1\"" \
        | sed -E 's/.*bounds="\[([0-9]+),([0-9]+)\]\[([0-9]+),([0-9]+)\]".*/\1 \2 \3 \4/')
    [[ -n "$b" ]] || { echo "no \"$1\" button on screen" >&2; return 0; }
    set -- $b
    adb shell input tap $(( ($1 + $3) / 2 )) $(( ($2 + $4) / 2 ))
}
value_line() { grep -o 'text="value: [^"]*"' <<<"$(dump)" || echo 'no value text'; }

adb shell am force-stop "$pkg"
adb shell am start -n "$pkg/.MainActivity" >/dev/null
sleep 4

tap_button Edit
sleep 2
adb shell input text billing
sleep 1
got=$(value_line)
check "an autofocused field opened on existing text types after it" \
    "$([[ "$got" == 'text="value: team-paymentsbilling"' ]] && echo true || echo false)" "$got"

tap_button Reset
sleep 2
adb shell input text X
sleep 1
got=$(value_line)
check "a value the app writes leaves the caret after it" \
    "$([[ "$got" == 'text="value: opsX"' ]] && echo true || echo false)" "$got"

adb shell am force-stop "$pkg"
[[ $failures == 0 ]] && echo "all checks passed" || { echo "$failures check(s) failed"; exit 1; }
