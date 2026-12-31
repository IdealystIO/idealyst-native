#!/usr/bin/env bash
# RustLayoutApply.kt on this machine, with no device (host/LayoutApplyCheck.kt
# says what it covers, ../host/run.sh what it needs).
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
bash "$here/../host/run.sh" LayoutApplyCheckKt "$here/host" RustLayoutApply.kt
