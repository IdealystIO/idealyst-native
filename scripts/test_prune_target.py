"""Regression tests for scripts/prune-target.py."""
import fcntl
import json
import os
from pathlib import Path
import runpy
import tempfile
import time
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

    def unit(self, n, features=(), profile=1, dep_fingerprint=10):
        h = f"{n:016x}"
        folder = self.debug / ".fingerprint" / f"test-ui-{h}"
        folder.mkdir(parents=True)
        stamp = folder / "lib-test_ui"
        stamp.write_text(h)
        stamp.with_suffix(".json").write_text(json.dumps(dict(
            target=123, path=456, profile=profile, features=json.dumps(features),
            rustc=7, rustflags=[], compile_kind=0,
            deps=[[42, "shared", False, dep_fingerprint]])))
        lib = self.debug / "deps" / f"libtest_ui-{h}.rlib"
        lib.write_bytes(b"archive")
        obj = self.debug / "deps" / f"test_ui-{h}.abc.def.rcgu.o"
        obj.write_bytes(b"object")
        cache = self.debug / "incremental" / f"test_ui-{n}"
        session = cache / "s-1-2-3"
        session.mkdir(parents=True)
        os.link(obj, session / "abc.o")
        for path in (folder, *folder.iterdir(), lib, obj, cache, session):
            os.utime(path, (n, n))
        return folder, lib, obj, cache

    def test_dependency_feature_variants_survive(self):
        variant = self.unit(3, dep_fingerprint=11)
        paths, hashes, caches = tool["plan"](self.debug)
        self.assertEqual((hashes, caches), (1, 1))
        self.assertTrue(set(self.old) <= set(paths))
        self.assertTrue(set(self.new + variant).isdisjoint(paths))

    def test_recent_output_access_or_fingerprint_write_keeps_entire_unit(self):
        now = time.time()
        fingerprint = next(self.old[0].glob("*.json"))
        for file, times in ((self.old[1], (now - 2 * 3600, 1)),
                            (fingerprint, (1, now - 2 * 3600))):
            with self.subTest(file=file.name):
                os.utime(file, times)
                self.assertEqual(prune(self.target), (0, 0))
                os.utime(file, (1, 1))
                os.utime(fingerprint, (1, 1))
        self.assertEqual(prune(self.target), (1, 1))

    def test_recent_incremental_cache_survives(self):
        work_product = self.old[3] / "s-1-2-3" / "work-products.bin"
        work_product.write_bytes(b"recent cache data")
        self.assertEqual(prune(self.target), (1, 0))

    def test_only_same_feature_and_profile_are_replaced(self):
        extra = self.unit(3, ["robot"])
        other = self.unit(4, profile=2)
        broken = self.unit(5)
        broken[1].unlink()
        self.assertEqual(prune(self.target), (1, 1))
        self.assertTrue(all(f.exists() for f in self.old))
        # Reading the JSON in a dry run can advance atime on some mounts.
        os.utime(next(self.old[0].glob("*.json")), (1, 1))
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
