#!/usr/bin/env bash
# The event half of RustHitSlop.kt on this machine, with no device: real
# MotionEvents and Android's own view dispatch, from the layoutlib and the
# Kotlin compiler Android Studio ships (host/HostCheck.kt says what it
# covers). CHECKLIST.md is what still needs an emulator.
#
# Needs Android Studio in /Applications, or ANDROID_STUDIO set to its
# Contents directory.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
runtime="$here/../../runtime/kotlin/io/idealyst/runtime"
studio="${ANDROID_STUDIO:-/Applications/Android Studio.app/Contents}"
java="$studio/jbr/Contents/Home/bin/java"
kotlin="$studio/plugins/Kotlin/kotlinc/lib"
layoutlib="$studio/plugins/design-tools"
for needed in "$java" "$kotlin/kotlin-compiler.jar" "$layoutlib/lib/layoutlib.jar"; do
    [[ -e "$needed" ]] || { echo "no $needed: install Android Studio or set ANDROID_STUDIO" >&2; exit 2; }
done

out="$(mktemp -d "${TMPDIR:-/tmp}/hit-slop-host.XXXXXX")"
trap 'rm -rf "$out"' EXIT
classpath="$layoutlib/lib/layoutlib.jar:$kotlin/kotlin-stdlib.jar"
for jar in "$studio"/plugins/android/lib/*.jar "$studio"/lib/*.jar; do classpath="$classpath:$jar"; done

"$java" -jar "$kotlin/kotlin-compiler.jar" -no-stdlib -nowarn -jvm-target 17 \
    -classpath "$classpath" -d "$out" "$here/host" "$runtime/RustHitSlop.kt"
"$java" -cp "$out:$classpath" io.idealyst.runtime.HostCheckKt "$layoutlib/resources/layoutlib/data"
