#!/usr/bin/env bash
# `pointer_events` through Android's own view dispatch on this machine, with no
# device (host/PointerEventsCheck.kt says what it covers, ../host/run.sh what it
# needs). host/*Stub*.kt stand in for what these files name besides
# Android's own.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
bash "$here/../host/run.sh" PointerEventsCheckKt "$here/host" \
    RustPointerEvents.kt RustPressDownLayout.kt RustHitSlop.kt \
    RustScrollViews.kt RustNestedScroll.kt
