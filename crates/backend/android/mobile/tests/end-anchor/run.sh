#!/usr/bin/env bash
# On-device check of an end-anchored `flat_list` (`ListAnchor::End`) on
# `RecyclerView` (see src/lib.rs): builds the probe app with the in-repo CLI,
# installs it on $ANDROID_SERIAL, and checks, with 50dp rows in a 400dp list:
#
#   1. it opens at its end: the last row's bottom is the list's bottom, and
#      on_at_end reported it;
#   2. an appended row and a grown last row keep it pinned;
#   3. scrolled up, a prepended page of 10 leaves the row the reader was
#      looking at where it was on screen, and a row arriving below does too;
#   4. scrolling to the top fires on_start_reached; scroll_to_end pins again;
#   5. three rows sit at the bottom of the list with no scroll range;
#   6. with rows of mixed sizes, scroll_to(1200) reads back 1200;
#   7. the list is the 400dp its style gives it;
#   8. in an end-anchored list of measured rows (labels sized by their
#      content), scroll_to_index(100) puts row 100 at the list's top (#2930).
#
# Checks read where rows are on screen, not `scroll_offset`: RecyclerView
# reports an offset estimated from the average laid-out row, which drifts
# once rows differ in size.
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
out="$repo/target/end-anchor-probe"
pkg=io.idealyst.endanchor

rm -rf "$out/app"; mkdir -p "$out/app"
cp -R "$here/src" "$out/app/"
sed "s|path = \"../../../../../|path = \"$repo/crates/|" "$here/Cargo.toml" >"$out/app/Cargo.toml"
cargo build -q -p idealyst-cli --manifest-path "$repo/Cargo.toml"
(cd "$out/app" && CARGO_TARGET_DIR="$out/cargo" "$repo/target/debug/idealyst" build --android >"$out/build.log" 2>&1) \
    || { tail -30 "$out/build.log"; exit 1; }
adb install -r "$out/app/dist/android/end-anchor-probe-0.0.1.apk" >/dev/null

failures=0
check() { if [[ "$2" == true ]]; then echo "PASS $1"; else echo "FAIL $1 ($3)"; failures=$((failures + 1)); fi; }
dump() {
    adb shell uiautomator dump /sdcard/end-anchor.xml >/dev/null
    adb shell cat /sdcard/end-anchor.xml | tr '>' '\n'
}
# "x1 y1 x2 y2" of the first node whose $1 attribute ends with $2.
bounds_by() {
    dump | grep -E "$1=\"[^\"]*$2\"" | head -1 \
        | sed -E 's/.*bounds="\[([0-9]+),([0-9]+)\]\[([0-9]+),([0-9]+)\]".*/\1 \2 \3 \4/'
}
# ... of the node whose text is exactly $1.
bounds() {
    dump | grep -F "text=\"$1\"" | head -1 \
        | sed -E 's/.*bounds="\[([0-9]+),([0-9]+)\]\[([0-9]+),([0-9]+)\]".*/\1 \2 \3 \4/'
}
center() { set -- $(bounds "$1"); [[ $# == 4 ]] || { echo "no \"$1\" on screen" >&2; exit 1; }; echo "$(( ($1 + $3) / 2 )) $(( ($2 + $4) / 2 ))"; }
tap() { adb shell input tap $(center "$1"); sleep 1; }
# Tap "Read", then print the status line.
status() { tap Read; dump | grep -o 'text="offset: [^"]*"' | head -1; }
expect() { # name, pattern, status
    check "$1" "$([[ "$3" == *"$2"* ]] && echo true || echo false)" "$3"
}

adb shell am force-stop "$pkg"
adb shell am start -n "$pkg/.MainActivity" >/dev/null
sleep 5

dpi=$(adb shell wm density | grep -o '[0-9]*' | tail -1)
dp() { echo $(( $1 * dpi / 160 )); }
set -- $(bounds_by class RecyclerView); list_bottom=$4
# Top of the row "row $1" (its text starts at the row's top), or empty.
top_of() { set -- $(bounds "row $1"); echo "${2:-}"; }
near() { [[ -n "$1" ]] && (( $1 - $2 >= -3 && $1 - $2 <= 3 )); }
# The last row, $1 dp tall, ends at the list's bottom.
pinned() { local t; t=$(top_of "$2"); near "$t" $(( list_bottom - $(dp "$1") )) && echo true || echo false; }

set -- $(bounds_by class RecyclerView)
check "a list styled 400dp tall is 400dp tall (#901)" \
    "$(near $(( $4 - $2 )) "$(dp 400)" && echo true || echo false)" "list $2..$4, 400dp = $(dp 400)px"

s=$(status)
check "opens at its end" "$(pinned 50 59)" "row 59 top $(top_of 59), list bottom $list_bottom"
expect "and reports it" 'at_end: true, events: T,' "$s"
tap Append
check "an appended row keeps it pinned" "$(pinned 50 60)" "row 60 top $(top_of 60)"
tap Grow
check "a grown last row keeps it pinned" "$(pinned 120 60)" "row 60 top $(top_of 60)"
tap Up; s=$(status); expect "scrolling up unpins" 'at_end: false, events: TF,' "$s"
# The second row text on screen: a row fully in view.
reader=$(dump | grep -o 'text="row [0-9]*"' | sed -n 2p | grep -o '[0-9]*')
before=$(top_of "$reader")
tap Prepend
after=$(top_of "$reader")
check "a prepended page leaves the reader's row where it was" "$(near "$after" "$before" && echo true || echo false)" "row $reader: $before -> $after"
tap Append
after=$(top_of "$reader")
check "a row arriving below does not move it" "$(near "$after" "$before" && echo true || echo false)" "row $reader: $before -> $after"
tap Top; s=$(status); expect "the top fires on_start_reached" 'events: TF, starts: 1' "$s"
tap End; s=$(status)
check "scroll_to_end pins again" "$(pinned 50 61)" "row 61 top $(top_of 61)"
expect "and reports it" 'at_end: true, events: TFT,' "$s"

tap Short; s=$(status); expect "short content has no scroll range" 'offset: 0, at_end: true' "$s"
# A row's text sits at the top of its 50dp row: row 0's text starts 150dp
# above the list's bottom edge.
set -- $(bounds "row 0"); row_top=$2
want=$(( list_bottom - 150 * dpi / 160 ))
check "short content sits at the bottom of the list" \
    "$([[ $(( row_top - want )) -ge -3 && $(( row_top - want )) -le 3 ]] && echo true || echo false)" \
    "row 0 top $row_top, expected $want (list bottom $list_bottom, ${dpi}dpi)"

# Rows of seven sizes (30..150dp): the handle's offset is summed from them,
# so scroll_to(1200) reads back 1200 (#902); RecyclerView's own estimate,
# the average laid-out row times the first row's index, does not.
tap Mixed; tap Up; s=$(status)
expect "with mixed row sizes, scroll_to reads back its offset" 'offset: 1200,' "$s"

# A measured row is laid out by its label's layout leaf, not the label's own
# text height; measured the second way when bound and grown to the first a
# pass later, each row in view moved the end-anchored list (#2930).
tap Chat; sleep 1
set -- $(dump | grep -E 'class="androidx.recyclerview.widget.RecyclerView"' | sed -n 2p \
    | sed -E 's/.*bounds="\[([0-9]+),([0-9]+)\]\[([0-9]+),([0-9]+)\]".*/\1 \2 \3 \4/')
chat_top=${2:-}
tap Jump; sleep 1
set -- $(bounds "chat 100"); row_top=${2:-}
check "scroll_to_index puts a measured row at the top of an end-anchored list" \
    "$(near "$row_top" "$chat_top" && echo true || echo false)" "chat 100 top ${row_top:-none}, list top ${chat_top:-none}"

[[ $failures == 0 ]] && echo "all checks passed" || { echo "$failures check(s) failed"; exit 1; }
