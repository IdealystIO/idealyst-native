#!/usr/bin/env bash
# Compile a check with the runtime Kotlin it covers and run it on this
# machine, with no device: real MotionEvents, views and drawing, from the
# layoutlib and the Kotlin compiler Android Studio ships.
#
#   run.sh <main class> <directory of the check's sources> <runtime .kt>...
#
# Needs Android Studio in /Applications, or ANDROID_STUDIO set to its
# Contents directory. Exits 2 without it.
set -euo pipefail

main="$1" check="$2"
shift 2
here="$(cd "$(dirname "$0")" && pwd)"
runtime="$here/../../runtime/kotlin/io/idealyst/runtime"
studio="${ANDROID_STUDIO:-/Applications/Android Studio.app/Contents}"
java="$studio/jbr/Contents/Home/bin/java"
kotlin="$studio/plugins/Kotlin/kotlinc/lib"
layoutlib="$studio/plugins/design-tools"
for needed in "$java" "$kotlin/kotlin-compiler.jar" "$layoutlib/lib/layoutlib.jar"; do
    [[ -e "$needed" ]] || { echo "no $needed: install Android Studio or set ANDROID_STUDIO" >&2; exit 2; }
done

out="$(mktemp -d "${TMPDIR:-/tmp}/android-host-check.XXXXXX")"
trap 'rm -rf "$out"' EXIT
classpath="$layoutlib/lib/layoutlib.jar:$kotlin/kotlin-stdlib.jar"
for jar in "$studio"/plugins/android/lib/*.jar "$studio"/lib/*.jar; do classpath="$classpath:$jar"; done

"$java" -jar "$kotlin/kotlin-compiler.jar" -no-stdlib -nowarn -jvm-target 17 \
    -classpath "$classpath" -d "$out" "$here/Layoutlib.kt" "$check" "${@/#/$runtime/}"
"$java" -cp "$out:$classpath" "io.idealyst.runtime.$main" "$layoutlib/resources/layoutlib/data"
