#!/bin/bash
# Run wasm32 browser tests in Playwright's headless Chrome without a
# chromedriver.
#
# Usage:
#   scripts/wasm-test-headless.sh [name filters] <test.wasm>...
#   scripts/wasm-test-headless.sh [name filters] -p <package> [--test <target>]...
#
# With -p, the script builds the package's wasm32 tests first
# (`cargo test --target wasm32-unknown-unknown --no-run`, plus any
# `--test` options, which pick test TARGETS) and runs every test binary
# that build lists. It exits non-zero if any binary has a failing test or
# reports no result.
#
# Name filters pick test FUNCTIONS inside each binary, and go before the
# wasm paths or -p:
#   --filter <name>  run only tests whose name contains <name> (once)
#   --exact          match the --filter name exactly
#   --skip <name>    leave out tests whose name contains <name> (repeatable)
# They are passed to wasm-bindgen-test-runner, which bakes them into the
# page it serves. A binary with no matching test is skipped (the runner
# answers `no tests to run!` without serving a page); the script fails
# only when the filters match no test in any binary. Example:
#   scripts/wasm-test-headless.sh --filter regression_popstate_navigates_back -p backend-web --lib
# Use a filter when you only need a few.
#
# Why: `cargo test --target wasm32-unknown-unknown` drives the browser
# through chromedriver, which must match the browser's major version. The
# chromedriver wasm-pack caches often lags the Chrome Playwright installs,
# and the session is refused. This script uses no driver: it starts the
# test runner (`scripts/wasm-glue-test-runner.sh`'s wrapper, so web-glue
# crates load) in serve-only mode (`NO_HEADLESS=1`), and
# `wasm-test-headless.py` loads the page in `chrome-headless-shell` over
# the DevTools pipe and waits for its `test result:` line. Nothing is
# installed, and no window opens.
#
# The page runs on the real clock and renders real frames, so tests may
# await `requestAnimationFrame` or a `ResizeObserver` delivery. A run whose
# output stays unchanged for WASM_BINDGEN_TEST_TIMEOUT seconds (default 60)
# fails. Chrome also gets the `goog:chromeOptions` args of the crate's
# `webdriver.json` (the -p package's directory, else the current one), as
# under chromedriver. It runs without a GPU unless those args include
# `--enable-gpu`, which a WebGPU canvas test needs.
#
# WASM_TEST_SCREENSHOTS=<dir> saves the pictures a test asks for as PNGs
# (`crates/backend/web/src/declarative_pixel_tests.rs`), to compare two
# builds on one machine.
#
# A test can ask for real mouse and touch input, which a script in the page
# cannot make: see `data-wasm-input` in `wasm-test-headless.py`, and
# `crates/backend/web/src/hit_slop_input_tests.rs` for its use.
#
# Needs: Playwright's `chrome-headless-shell` under
# ~/Library/Caches/ms-playwright (or $PLAYWRIGHT_BROWSERS_PATH), installed
# by any Playwright setup. Override the binary with HEADLESS_SHELL.


root="$(cd "$(dirname "$0")/.." && pwd)"
runner="$root/target/wasm-glue-test-runner/release/wasm-glue-test-runner"

find_shell() {
    if [ -n "${HEADLESS_SHELL:-}" ]; then
        echo "$HEADLESS_SHELL"
        return
    fi
    local cache="${PLAYWRIGHT_BROWSERS_PATH:-$HOME/Library/Caches/ms-playwright}"
    # Newest install first.
    ls -d "$cache"/chromium_headless_shell-* 2>/dev/null | sort -t- -k2 -n -r | while read -r dir; do
        found=$(find "$dir" -name chrome-headless-shell -type f -perm -u+x 2>/dev/null | head -1)
        if [ -n "$found" ]; then
            echo "$found"
            break
        fi
    done
}

free_port() {
    python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1]); s.close()'
}

usage() {
    sed -n '2,55p' "$0" | sed 's/^# \{0,1\}//'
    exit 2
}

[ $# -gt 0 ] || usage

# Name filters for wasm-bindgen-test-runner (its `[FILTER] --exact --skip`).
filter_args=()
while [ $# -gt 0 ]; do
    case "$1" in
        --filter)
            [ $# -ge 2 ] || usage
            if [ -n "${have_filter:-}" ]; then
                echo "only one --filter (wasm-bindgen-test-runner takes one); use --skip to narrow it" >&2
                exit 2
            fi
            have_filter=1
            filter_args+=("$2")
            shift 2
            ;;
        --exact)
            filter_args+=(--exact)
            shift
            ;;
        --skip)
            [ $# -ge 2 ] || usage
            filter_args+=(--skip "$2")
            shift 2
            ;;
        -h|--help)
            usage
            ;;
        *)
            break
            ;;
    esac
done
[ $# -gt 0 ] || usage

wasms=()
webdriver="$PWD/webdriver.json"
if [ "$1" = "-p" ]; then
    shift
    [ $# -gt 0 ] || usage
    pkg=$1
    shift
    list=$(cd "$root" && cargo test -p "$pkg" --target wasm32-unknown-unknown --no-run "$@" 2>&1)
    status=$?
    if [ $status -ne 0 ]; then
        echo "$list" | tail -30
        exit $status
    fi
    while read -r path; do
        wasms+=("$root/$path")
    done < <(echo "$list" | sed -n 's/.*Executable .*(\(.*\.wasm\)).*/\1/p')
    # `path+file:///…/crate#name@version`
    crate_dir=$(cd "$root" && cargo pkgid -p "$pkg" | sed 's/^path+file:\/\///; s/#.*//')
    webdriver="$crate_dir/webdriver.json"
    if [ ${#wasms[@]} -eq 0 ]; then
        echo "no wasm32 test binaries built for $pkg" >&2
        exit 1
    fi
else
    # Absolute paths: the runner wrapper runs wasm-bindgen-test-runner from
    # a directory next to the binary, where a relative path no longer resolves.
    for wasm in "$@"; do
        case "$wasm" in
            /*) wasms+=("$wasm") ;;
            *) wasms+=("$PWD/$wasm") ;;
        esac
    done
fi

shell=$(find_shell)
if [ -z "$shell" ] || [ ! -x "$shell" ]; then
    echo "no chrome-headless-shell found under Playwright's cache; set HEADLESS_SHELL" >&2
    exit 1
fi

# The runner wrapper; building it is what scripts/wasm-glue-test-runner.sh does.
env -u CARGO_BUILD_TARGET -u RUSTFLAGS -u CARGO_ENCODED_RUSTFLAGS \
    cargo build -q --release --manifest-path "$root/Cargo.toml" \
    -p wasm-carve --bin wasm-glue-test-runner --target-dir "$root/target/wasm-glue-test-runner" || exit 1

work=$(mktemp -d /tmp/wasm-test-headless.XXXXXX)
failed=0
matched=0
for wasm in "${wasms[@]}"; do
    name=$(basename "$wasm" .wasm)
    port=$(free_port)
    echo "== $name"
    NO_HEADLESS=1 WASM_BINDGEN_TEST_ADDRESS="127.0.0.1:$port" "$runner" "$wasm" "${filter_args[@]}" \
        >"$work/$name.serve.log" 2>&1 &
    serve_pid=$!
    up=0
    for _ in $(seq 1 60); do
        if curl -s -o /dev/null "http://127.0.0.1:$port/"; then
            up=1
            break
        fi
        if ! kill -0 "$serve_pid" 2>/dev/null; then
            break
        fi
        sleep 1
    done
    status=1
    if [ $up -eq 1 ]; then
        python3 -I "$root/scripts/wasm-test-headless.py" "$shell" "http://127.0.0.1:$port/" "$webdriver"
        status=$?
    fi
    # The wrapper runs wasm-bindgen-test-runner as a child: stop both.
    pkill -P "$serve_pid" 2>/dev/null
    kill "$serve_pid" 2>/dev/null
    wait "$serve_pid" 2>/dev/null
    if [ $up -ne 1 ] && [ ${#filter_args[@]} -gt 0 ] && grep -q "no tests to run!" "$work/$name.serve.log"; then
        echo "   no test matches the filters"
        continue
    fi
    matched=1
    if [ $up -ne 1 ]; then
        echo "   the test server never came up:"
        tail -20 "$work/$name.serve.log"
        failed=1
        continue
    fi
    [ $status -eq 0 ] || failed=1
done
rm -rf "$work"
if [ $matched -eq 0 ]; then
    echo "the filters matched no test in any binary" >&2
    exit 1
fi
exit $failed
