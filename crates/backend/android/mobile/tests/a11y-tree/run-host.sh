#!/usr/bin/env bash
# What TalkBack can reach, from Android's own accessibility tree of the
# runtime's views, on this machine with no device (host/A11yTreeCheck.kt says
# what it covers, ../host/run.sh what it needs). host/Stubs.kt stands in for
# what these files name besides Android's own.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
bash "$here/../host/run.sh" A11yTreeCheckKt "$here/host" \
    RustLabel.kt RustLinkSpan.kt RustSelectableText.kt RustPressDownLayout.kt \
    RustPointerEvents.kt RustHitSlop.kt RustLinkLayout.kt RustScrollViews.kt RustNestedScroll.kt
