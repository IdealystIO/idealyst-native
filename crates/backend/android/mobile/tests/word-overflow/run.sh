#!/usr/bin/env bash
# On-device regression run for a label whose word is wider than its box
# (see src/lib.rs): builds the probe app with the in-repo CLI, installs it
# on the one device `adb` sees (or $ANDROID_SERIAL), and checks:
#
#   1. "NOTIFICATIONS" in a box narrower than the word stays one line, so
#      its label is shorter than "ACTIVE now", which breaks between words;
#   2. that label is wider than its box: the word overflows it whole.
#      (The boxes and the page declare `overflow: visible`: an Android
#      parent clips each child to the child's box otherwise, for any overhang.)
#
# Needs: ANDROID_HOME with an NDK and build-tools, and the
# aarch64-linux-android rust target.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
repo="$(cd "$here/../../../../../.." && pwd)"
out="$repo/target/word-overflow-probe"
pkg=io.idealyst.wordoverflow

rm -rf "$out/app"; mkdir -p "$out/app"
cp -R "$here/src" "$out/app/"
sed "s|path = \"../../../../../|path = \"$repo/crates/|" "$here/Cargo.toml" >"$out/app/Cargo.toml"
cargo build -q -p idealyst-cli --manifest-path "$repo/Cargo.toml"
(cd "$out/app" && CARGO_TARGET_DIR="$out/cargo" "$repo/target/debug/idealyst" build --android >"$out/build.log" 2>&1) \
    || { tail -30 "$out/build.log"; exit 1; }
adb install -r "$out/app/dist/android/word-overflow-probe-0.0.1.apk" >/dev/null

failures=0
check() { if [[ "$2" == true ]]; then echo "PASS $1"; else echo "FAIL $1 ($3)"; failures=$((failures + 1)); fi; }
# "left top right bottom" of the node whose text is $1, and of its parent box.
bounds_of() {
    adb shell uiautomator dump /sdcard/word-overflow.xml >/dev/null
    adb shell cat /sdcard/word-overflow.xml | tr '>' '\n' | grep "text=\"$1\"" \
        | sed -E 's/.*bounds="\[([0-9]+),([0-9]+)\]\[([0-9]+),([0-9]+)\]".*/\1 \2 \3 \4/'
}

adb shell am force-stop "$pkg"
adb shell am start -n "$pkg/.MainActivity" >/dev/null
sleep 4

read -r l1 t1 r1 b1 <<<"$(bounds_of NOTIFICATIONS)"
read -r l2 t2 r2 b2 <<<"$(bounds_of 'ACTIVE now')"
check "a word wider than its box stays one line" \
    "$([[ $((b1 - t1)) -lt $((b2 - t2)) ]] && echo true || echo false)" \
    "NOTIFICATIONS $((b1 - t1))px tall, ACTIVE now $((b2 - t2))px"
# The labels' real frames, in tree order (NOTIFICATIONS first): a node's
# uiautomator bounds are clipped to its parent, so they never show an overhang.
widths=($(adb shell dumpsys activity top | grep 'io.idealyst.runtime.RustLabel' \
    | sed -E 's/.* ([0-9-]+),[0-9-]+-([0-9-]+),[0-9-]+.*/\2 \1/' | awk '{ print $1 - $2 }'))
check "and its label reaches past the box: the word overflows it whole" \
    "$([[ ${widths[0]:-0} -gt ${widths[1]:-0} ]] && echo true || echo false)" \
    "NOTIFICATIONS ${widths[0]:-?}px wide, ACTIVE now ${widths[1]:-?}px in the same width of box"

adb shell am force-stop "$pkg"
[[ $failures == 0 ]] && echo "all checks passed" || { echo "$failures check(s) failed"; exit 1; }
