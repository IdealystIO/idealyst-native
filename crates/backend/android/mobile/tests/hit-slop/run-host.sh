#!/usr/bin/env bash
# The event half of RustHitSlop.kt on this machine, with no device
# (host/HostCheck.kt says what it covers, ../host/run.sh what it needs).
# CHECKLIST.md is what still needs an emulator.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
bash "$here/../host/run.sh" HostCheckKt "$here/host" RustHitSlop.kt RustPointerEvents.kt
