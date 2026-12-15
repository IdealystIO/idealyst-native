"""Exercise the iOS host script without building or installing an app."""
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest


class SmokeCleanup(unittest.TestCase):
    def test_simulator_bundle_is_temporary_even_on_link_failure(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            script = Path("crates/dev/newcore-ios-smoke/host/run-sim.sh")
            copy = root / script
            copy.parent.mkdir(parents=True)
            shutil.copyfile(Path(__file__).resolve().parents[1] / script, copy)
            for name, code in [("cargo", 0), ("xcrun", 42)]:
                stub = root / name
                stub.write_text(f"#!/bin/sh\nexit {code}\n")
                stub.chmod(0o755)
            env = dict(os.environ, PATH=f"{root}:{os.environ['PATH']}")
            bundle = root / "target/idealyst/newcore-ios-smoke/NewcoreIosSmoke.app"
            for flags in [[], ["--keep-build"]]:
                run = subprocess.run(["bash", copy, *flags], env=env)
                self.assertEqual(run.returncode, 42)
                self.assertEqual(bundle.exists(), bool(flags))


if __name__ == "__main__":
    unittest.main()
