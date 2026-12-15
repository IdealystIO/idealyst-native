"""Run after build.sh on an explicitly selected, booted emulator."""
import os
import re
import subprocess
import time
import xml.etree.ElementTree as ET
from pathlib import Path

serial = os.environ["ANDROID_SERIAL"]
if not re.fullmatch(r"emulator-[0-9]+", serial):
    raise SystemExit("Select a dedicated emulator")


def device(*args):
    subprocess.run(["adb", "devices"], check=True)
    return subprocess.check_output(["adb", "-s", serial, *args], text=True)


def snapshot():
    device("shell", "uiautomator", "dump", "/sdcard/keyed-move.xml")
    tree = ET.fromstring(device("shell", "cat", "/sdcard/keyed-move.xml"))
    return [n.attrib for n in tree.iter("node") if n.get("package") == "io.idealyst.keyedmove"]


def tap(nodes, label):
    node = next(n for n in nodes if n["text"].lower() == label)
    x, y, right, bottom = map(int, re.findall(r"\d+", node["bounds"]))
    device("shell", "input", "tap", str((x + right) // 2), str((y + bottom) // 2))
    time.sleep(1)


def check(nodes, order):
    fields = [n for n in nodes if n["text"].startswith("row")]
    actual = [(n["text"], n["focused"], n["bounds"]) for n in fields]
    print(actual)
    assert [n["text"] for n in fields] == order, nodes
    assert [n["text"] for n in fields if n["focused"] == "true"] == ["row3"]
    tops = [int(re.findall(r"\d+", n["bounds"])[1]) for n in fields]
    assert tops[0] < tops[1] < tops[2]


apk = Path(__file__).resolve().parents[6] / "target/keyed-move-probe/app/dist/android/keyed-move-probe-0.0.1.apk"
device("install", "-r", str(apk))
device("shell", "am", "start", "-W", "-n", "io.idealyst.keyedmove/.MainActivity")
time.sleep(2)
tap(snapshot(), "row3")
before = snapshot()
check(before, ["row1", "row2", "row3"])
tap(before, "reverse")
check(snapshot(), ["row3", "row2", "row1"])
