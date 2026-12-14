#!/usr/bin/env bash
# On-device regression run for a focusable `view` on Android (#3034, see
# src/lib.rs): builds the probe app with the in-repo CLI, installs it on
# $ANDROID_SERIAL, and checks:
#
#   1. a tap on "Term" focuses it (on_focus_change true);
#   2. hardware keys it doesn't prevent arrive as Typed text, and their
#      releases reach on_key_up;
#   3. Enter is a key, never text;
#   4. a key its on_key_down prevents ("x") is not text, and the app's on_key
#      listener still hears it;
#   5. Ctrl+V pastes the clipboard's text as Paste (input keycombination,
#      API 33+);
#   6. the input connection (FocusViewProbe.kt): a commit is Typed, a
#      finished composition and a commit that ends one are Ime, a delete is
#      a Backspace key, a return is an Enter key, Paste is Paste;
#   7. ViewHandle::blur and focus move its focus;
#   8. a tap on the keys-only "Keys" view moves focus there; its keys reach
#      its on_key_down and none become Term's text.
#
# ANDROID_SERIAL is required, not defaulted: `adb` without it picks whatever
# device is attached, which may be someone's kiosk tablet.
#
# Needs: ANDROID_HOME with an NDK and build-tools, and the
# aarch64-linux-android rust target.
set -euo pipefail

: "${ANDROID_SERIAL:?set ANDROID_SERIAL to the emulator to run on (see adb devices)}"
export ANDROID_SERIAL

here="$(cd "$(dirname "$0")" && pwd)"
repo="$(cd "$here/../../../../../.." && pwd)"
out="$repo/target/focus-view-probe"
pkg=io.idealyst.focusview

rm -rf "$out/app"; mkdir -p "$out/app"
cp -R "$here/src" "$here/kotlin" "$out/app/"
sed "s|path = \"../../../../../|path = \"$repo/crates/|" "$here/Cargo.toml" >"$out/app/Cargo.toml"
cargo build -q -p idealyst-cli --manifest-path "$repo/Cargo.toml"
(cd "$out/app" && CARGO_TARGET_DIR="$out/cargo" "$repo/target/debug/idealyst" build --android >"$out/build.log" 2>&1) \
    || { tail -30 "$out/build.log"; exit 1; }
adb install -r "$out/app/dist/android/focus-view-probe-0.0.1.apk" >/dev/null

failures=0
check() { if [[ "$2" == true ]]; then echo "PASS $1"; else echo "FAIL $1 ($3)"; failures=$((failures + 1)); fi; }
dump() {
    adb shell uiautomator dump /sdcard/focus-view.xml >/dev/null
    adb shell cat /sdcard/focus-view.xml | tr '>' '\n'
}
bounds() {
    dump | grep "text=\"$1\"" | head -1 \
        | sed -E 's/.*bounds="\[([0-9]+),([0-9]+)\]\[([0-9]+),([0-9]+)\]".*/\1 \2 \3 \4/'
}
center() { set -- $(bounds "$1"); [[ $# == 4 ]] || { echo "no \"$1\" on screen" >&2; exit 1; }; echo "$(( ($1 + $3) / 2 )) $(( ($2 + $4) / 2 ))"; }
tap() { adb shell input tap $(center "$1"); sleep 1; }
status() { dump | grep -o 'text="focused: [^"]*"' | head -1; }
keys() { dump | grep -o 'text="keys: [^"]*"' | head -1; }
keys_only() { dump | grep -o 'text="keys-only: [^"]*"' | head -1; }
field() { status | grep -o "$1: [^,]*" | head -1 | sed "s/^$1: //"; }
has() { [[ "$1" == *"$2"* ]] && echo true || echo false; }

adb shell am force-stop "$pkg"
adb logcat -c
adb shell am start -n "$pkg/.MainActivity" >/dev/null
sleep 4

tap Term
s=$(status)
check "a tap focuses the view" "$(has "$s" 'focused: true')" "$s"

adb shell input text hello; sleep 1
s=$(status)
check "unprevented keys are Typed text" "$(has "$s" 'text: [hello], sources: [ttttt]')" "$s"
check "on_key_up hears the releases" "$([[ "$(field ups)" -ge 5 ]] && echo true || echo false)" "$s"

adb shell input keyevent ENTER; sleep 1
s=$(status); k=$(keys)
check "Enter is a key, not text" "$([[ "$s" == *'text: [hello],'* && "$k" == *Enter* ]] && echo true || echo false)" "$s / $k"

before=$(field app)
adb shell input text x; sleep 1
s=$(status); k=$(keys); after=$(field app)
check "a prevented key is not text" "$([[ "$s" == *'text: [hello],'* && "$k" == *' x '* ]] && echo true || echo false)" "$s / $k"
check "the app's on_key hears the prevented key" "$([[ "$after" -gt "$before" ]] && echo true || echo false)" "app $before -> $after"

tap Copy
adb shell input keycombination KEYCODE_CTRL_LEFT KEYCODE_V; sleep 1
s=$(status)
check "Ctrl+V pastes" "$(has "$s" 'text: [hellopasted], sources: [tttttp]')" "$s"

tap Ime
sleep 1
s=$(status); k=$(keys)
check "the input connection's checks pass" "$(has "$s" 'ime: 0')" "$s"
adb logcat -d | grep -o '\[focus-view\] FAIL.*' || true
check "commit, composition, paste reach on_text" "$(has "$s" 'text: [hellopastedab日本Zpasted], sources: [tttttptiip]')" "$s"
check "a soft delete and return are keys" "$([[ "$k" == *Backspace* && $(grep -o Enter <<<"$k" | wc -l) -ge 2 ]] && echo true || echo false)" "$k"

tap Blur
s=$(status)
check "ViewHandle::blur drops focus" "$(has "$s" 'focused: false')" "$s"
tap Focus
s=$(status)
check "ViewHandle::focus takes it back" "$(has "$s" 'focused: true')" "$s"

tap Keys
adb shell input text k; sleep 1
s=$(status); ko=$(keys_only)
check "a press moves focus to the keys-only view" "$(has "$s" 'focused: false')" "$s"
check "its keys reach it and are no one's text" "$([[ "$ko" == *' k '* || "$ko" == *'[k '* ]] && [[ "$s" == *'Zpasted],'* ]] && echo true || echo false)" "$s / $ko"

[[ $failures == 0 ]] && echo "all checks passed" || { echo "$failures check(s) failed"; exit 1; }
