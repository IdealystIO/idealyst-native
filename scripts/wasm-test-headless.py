"""Load a wasm-bindgen-test page in chrome-headless-shell and wait for it.

Usage: wasm-test-headless.py <chrome-headless-shell> <url> <webdriver.json>

The last is the crate's chromedriver capabilities file, which need not
exist; its Chrome args are passed to the browser.

Drives the browser over `--remote-debugging-pipe` (NUL-delimited DevTools
JSON on fds 3 and 4, so only the standard library is needed) and reads the
runner's `#output` element until it reports `test result:`. The page runs
on the real clock and renders real frames, so `requestAnimationFrame` and
`ResizeObserver` callbacks arrive as they do in a headed browser. Exits 0
only for `test result: ok.`.

`WASM_BINDGEN_TEST_TIMEOUT` (seconds, default 60) is how long the output
may stay unchanged before the run is given up: a hung test, or a panic
that stopped the module.

`WASM_TEST_SCREENSHOTS` (a directory) saves the pictures tests ask for.
Such a page has `window.__wasmTestScreenshots` set to true; a test sets
`data-screenshot="<name> <width> <height>"` on `<html>` and waits for the
attribute to go. The window has that size while `<name>.png` is taken.

A test can also ask for real (trusted) mouse and touch input, which no
script can make. The page has `window.__wasmTestInput` set to true, so a
test under another driver can tell and skip. The test sets
`data-wasm-input` on `<html>` and waits for the attribute to go. Its value
is `mouse` or `touch` followed by steps, each `down`, `move` or `up` with x
and y in CSS px of the viewport: `touch down 114 134 up 114 134`. The mouse
button counts as held only within one request, so a drag is one request.
"""

import base64

import json
import os
import re
import select
import shutil
import subprocess
import sys
import tempfile
import time


class Browser:
    def __init__(self, shell, profile, extra_args):
        to_browser_read, self.write_fd = os.pipe()
        self.read_fd, from_browser_write = os.pipe()

        def place_pipes():
            # Duplicate first: either end may already sit on fd 3 or 4.
            read_end = os.dup(to_browser_read)
            write_end = os.dup(from_browser_write)
            while read_end < 5 or write_end < 5:
                read_end, write_end = os.dup(read_end), os.dup(write_end)
            os.dup2(read_end, 3)
            os.dup2(write_end, 4)

        self.process = subprocess.Popen(
            [
                shell,
                "--headless=new",
                "--no-sandbox",
                # A crate that needs the machine's GPU (a WebGPU canvas) says so
                # with `--enable-gpu` in its webdriver.json.
                *([] if "--enable-gpu" in extra_args else ["--disable-gpu"]),
                "--remote-debugging-pipe",
                "--user-data-dir=" + profile,
                *extra_args,
                "about:blank",
            ],
            preexec_fn=place_pipes,
            pass_fds=(3, 4),
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        os.close(to_browser_read)
        os.close(from_browser_write)
        self.buffer = b""
        self.next_id = 0

    def call(self, method, params=None, session=None, timeout=30.0):
        """Send a command and return its result, or `None` if the browser
        does not answer in `timeout` (a test is blocking the page)."""
        self.next_id += 1
        message = {"id": self.next_id, "method": method, "params": params or {}}
        if session:
            message["sessionId"] = session
        os.write(self.write_fd, json.dumps(message).encode() + b"\0")
        deadline = time.monotonic() + timeout
        while True:
            while b"\0" in self.buffer:
                raw, self.buffer = self.buffer.split(b"\0", 1)
                reply = json.loads(raw)
                if reply.get("id") == self.next_id:
                    return reply.get("result", {})
            left = deadline - time.monotonic()
            if left <= 0 or not select.select([self.read_fd], [], [], left)[0]:
                return None
            chunk = os.read(self.read_fd, 65536)
            if not chunk:
                sys.exit("   the browser exited")
            self.buffer += chunk

    def close(self):
        self.process.kill()
        self.process.wait()


def run(browser, url, idle_limit):
    """The page's test output, and whether it reached a result."""
    targets = browser.call("Target.getTargets")["targetInfos"]
    page = next(t for t in targets if t["type"] == "page")
    session = browser.call(
        "Target.attachToTarget", {"targetId": page["targetId"], "flatten": True}
    )["sessionId"]
    browser.call("Emulation.setFocusEmulationEnabled", {"enabled": True}, session)
    browser.call("Page.enable", {}, session)
    browser.call(
        "Page.addScriptToEvaluateOnNewDocument",
        {"source": "window.__wasmTestInput = true"},
        session,
    )
    shots = os.environ.get("WASM_TEST_SCREENSHOTS")
    if shots:
        os.makedirs(shots, exist_ok=True)
        browser.call(
            "Page.addScriptToEvaluateOnNewDocument",
            {"source": "window.__wasmTestScreenshots = true"},
            session,
        )
    browser.call("Page.navigate", {"url": url}, session)

    output = ""
    changed = time.monotonic()
    while time.monotonic() - changed < idle_limit:
        reply = browser.call(
            "Runtime.evaluate",
            {
                "expression": "[(document.getElementById('output') || {}).textContent || '',"
                " document.documentElement?.dataset.wasmInput || '']",
                "returnByValue": True,
            },
            session,
            timeout=idle_limit,
        )
        if reply is None:
            break
        if shots:
            take_screenshot(browser, session, shots)
        # No value while the navigation replaces the page's context.
        text, steps = reply.get("result", {}).get("value", (output, ""))
        if steps:
            send_input(browser, session, steps)
        if text != output:
            output, changed = text, time.monotonic()
        if re.search(r"^test result:", output, re.M):
            return output, True
        time.sleep(0.1)
    return output, False


def send_input(browser, session, request):
    """Send the mouse or touch steps a test asked for, then tell it."""
    device, *words = request.split()
    held = False
    for kind, x, y in zip(words[::3], words[1::3], words[2::3]):
        at = {"x": float(x), "y": float(y)}
        if device == "touch":
            method = "Input.dispatchTouchEvent"
            params = {
                "type": {"down": "touchStart", "move": "touchMove", "up": "touchEnd"}[kind],
                "touchPoints": [] if kind == "up" else [at],
            }
        else:
            method = "Input.dispatchMouseEvent"
            held = kind == "down" or (held and kind == "move")
            params = {
                "type": {"down": "mousePressed", "move": "mouseMoved", "up": "mouseReleased"}[kind],
                "button": "left" if held or kind == "up" else "none",
                "buttons": 1 if held else 0,
                "clickCount": 0 if kind == "move" else 1,
                **at,
            }
        browser.call(method, params, session)
    browser.call(
        "Runtime.evaluate",
        {"expression": "delete document.documentElement.dataset.wasmInput"},
        session,
    )


def take_screenshot(browser, session, directory):
    """Take the picture the page is waiting for, if it is."""

    def evaluate(expression):
        reply = browser.call(
            "Runtime.evaluate",
            {"expression": expression, "returnByValue": True},
            session,
        )
        return ((reply or {}).get("result") or {}).get("value")

    request = evaluate("document.documentElement?.dataset.screenshot || ''")
    asked = re.fullmatch(r"([\w-]+) (\d+) (\d+)", request or "")
    if not asked:
        return
    name, width, height = asked[1], int(asked[2]), int(asked[3])
    browser.call(
        "Emulation.setDeviceMetricsOverride",
        {"width": width, "height": height, "deviceScaleFactor": 1, "mobile": False},
        session,
    )
    # Let the new size's media queries, resize callbacks and transitions run.
    time.sleep(0.5)
    shot = browser.call("Page.captureScreenshot", {"format": "png"}, session)
    if shot and "data" in shot:
        with open(os.path.join(directory, name + ".png"), "wb") as file:
            file.write(base64.b64decode(shot["data"]))
    browser.call("Emulation.clearDeviceMetricsOverride", {}, session)
    evaluate("delete document.documentElement.dataset.screenshot")


def chrome_args(webdriver_json):
    if not os.path.exists(webdriver_json):
        return []
    with open(webdriver_json) as file:
        return json.load(file).get("goog:chromeOptions", {}).get("args", [])


def main():
    shell, url, webdriver_json = sys.argv[1:4]
    idle_limit = float(os.environ.get("WASM_BINDGEN_TEST_TIMEOUT", "60"))
    profile = tempfile.mkdtemp(prefix="wasm-test-headless-profile.")
    browser = Browser(shell, profile, chrome_args(webdriver_json))
    try:
        output, finished = run(browser, url, idle_limit)
    finally:
        browser.close()
        shutil.rmtree(profile, ignore_errors=True)
    print(output.strip() or "   no test output on the page")
    if not finished:
        print(f"   gave up: no result, and no new output for {idle_limit:g}s")
    sys.exit(0 if re.search(r"^test result: ok\.", output, re.M) else 1)


if __name__ == "__main__":
    main()
