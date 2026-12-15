"""Regression tests for scripts/prune-target.py."""
import fcntl
import json
import os
from pathlib import Path
import runpy
import tempfile
import unittest

tool = runpy.run_path(str(Path(__file__).with_name("prune-target.py")))
prune = tool["prune"]


class PruneTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.target = Path(tmp.name)
        self.debug = self.target / "debug"
        (self.debug / "deps").mkdir(parents=True)
        (self.debug / "incremental").mkdir()
        self.old = self.unit(1)
        self.new = self.unit(2)

    def unit(self, n, features=(), profile=1):
        h = f"{n:016x}"
        folder = self.debug / ".fingerprint" / f"test-ui-{h}"
        folder.mkdir(parents=True)
        stamp = folder / "lib-test_ui"
        stamp.write_text(h)
        os.utime(stamp, (n, n))
        stamp.with_suffix(".json").write_text(json.dumps(dict(
            target=123, path=456, profile=profile, features=json.dumps(features),
            rustc=7, rustflags=[], compile_kind=0, deps=[n])))
        lib = self.debug / "deps" / f"libtest_ui-{h}.rlib"
        lib.write_bytes(b"archive")
        obj = self.debug / "deps" / f"test_ui-{h}.abc.def.rcgu.o"
        obj.write_bytes(b"object")
        cache = self.debug / "incremental" / f"test_ui-{n}"
        session = cache / "s-1-2-3"
        session.mkdir(parents=True)
        os.link(obj, session / "abc.o")
        return folder, lib, obj, cache

    def test_only_same_feature_and_profile_are_replaced(self):
        extra = self.unit(3, ["robot"])
        other = self.unit(4, profile=2)
        broken = self.unit(5)
        broken[1].unlink()
        self.assertEqual(prune(self.target), (1, 1))
        self.assertTrue(all(f.exists() for f in self.old))
        self.assertEqual(prune(self.target, True), (1, 1))
        self.assertFalse(any(f.exists() for f in self.old))
        self.assertTrue(all(f.exists() for f in self.new + extra + other))
        self.assertEqual(prune(self.target, True), (0, 0))

    def test_shared_and_unidentified_caches_survive(self):
        os.link(self.new[2], self.old[3] / "s-1-2-3" / "other.o")
        unknown = self.debug / "incremental/test_ui-unknown"
        unknown.mkdir()
        self.assertEqual(prune(self.target, True), (1, 0))
        self.assertTrue(self.old[3].exists() and unknown.exists())

    def test_busy_target_is_untouched(self):
        for name in [".cargo-lock", ".cargo-build-lock", ".cargo-artifact-lock"]:
            with (self.debug / name).open("w") as lock:
                fcntl.flock(lock, fcntl.LOCK_EX)
                self.assertIsNone(prune(self.target, True))
                self.assertTrue(all(f.exists() for f in self.old))

    def test_external_hard_link_does_not_count_as_freed_space(self):
        os.link(self.old[1], self.target / "keep")
        self.assertEqual(tool["reclaimable"]([self.old[1]]), 0)

    def test_symlinked_deps_are_refused(self):
        (self.debug / "deps").rename(self.target / "external")
        (self.debug / "deps").symlink_to(self.target / "external")
        with self.assertRaises(ValueError):
            prune(self.target, True)
        self.assertTrue(self.old[1].exists())


if __name__ == "__main__":
    unittest.main()
