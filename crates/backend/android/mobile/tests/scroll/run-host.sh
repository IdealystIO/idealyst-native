#!/usr/bin/env bash
# Nested scrollers and a scroller's border on this machine, with no device
# (host/ScrollCheck.kt says what it covers, ../host/run.sh what it needs).
# CHECKLIST.md is what still needs an emulator.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
bash "$here/../host/run.sh" ScrollCheckKt "$here/host" \
    RustNestedScroll.kt RustScrollViews.kt RustTwoAxisScrollView.kt RustVirtualGrid.kt \
    RustRecyclerView.kt RustViewStyle.kt RustBorderDrawable.kt RustPointerEvents.kt
