"""Regression tests for scripts/prune-target.py."""
import fcntl
import json
import os
from pathlib import Path
import runpy
import shutil
import subprocess
import sys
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


@unittest.skipUnless(sys.platform == "darwin" and shutil.which("rustc"), "needs rustc on macOS")
class DeadObjectTest(unittest.TestCase):
    """Real rustc builds with the dev profile's `split-debuginfo = "unpacked"`."""

    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.target = Path(tmp.name).resolve()
        self.debug = self.target / "debug"
        self.deps = self.debug / "deps"
        for folder in (self.deps, self.debug / ".fingerprint"):
            folder.mkdir(parents=True)
        self.source = self.target / "lib.rs"

    def build(self, kind, name, *args):
        subprocess.run(["rustc", "--edition=2021", "--crate-name", name, *kind,
                        "-g", "-Csplit-debuginfo=unpacked", "-Cextra-filename=-" + "0" * 16,
                        f"-Cincremental={self.debug / 'incremental'}", "--out-dir", str(self.deps),
                        *args, str(self.source)], check=True, cwd=self.target)

    def rebuild(self, kind, name):
        for n in (1, 2, 3):
            self.source.write_text(f"pub fn value() -> u32 {{ {n} }}\n"
                                   "#[test] fn fails() { assert_eq!(value(), 0); }\n")
            self.build(kind, name)

    def age(self):
        for f in self.deps.iterdir():
            os.utime(f, (1, 1))

    def objects(self):
        return set(self.deps.glob("*.rcgu.o"))

    def assert_only_cache_anchors_left(self, dead):
        """Of the dead objects, only one name per inode the cache shares stays."""
        inodes = [o.stat().st_ino for o in dead]
        self.assertEqual(len(inodes), len(set(inodes)))
        self.assertTrue(all(o.stat().st_nlink > 1 for o in dead))

    def test_rebuilds_leave_stale_rcgu_sets_3960(self):
        self.rebuild(["--test"], "app")
        binary = self.deps / ("app-" + "0" * 16)
        live = tool["debug_map"](str(binary))
        before = self.objects()
        stale = {o for o in before if o.name not in live}
        self.assertTrue(stale, "rustc no longer leaves old objects: this pruning can go")
        self.age()
        prune(self.target, True)
        self.assertLess(len(self.objects()), len(before))
        self.assertTrue(before - stale <= self.objects(), "a live object was deleted")
        self.assert_only_cache_anchors_left(self.objects() - (before - stale))
        # The binary's DWARF is all still there: a panic names its file and line.
        run = subprocess.run([str(binary)], capture_output=True, text=True,
                             env=dict(os.environ, RUST_BACKTRACE="1"))
        self.assertRegex(run.stdout + run.stderr, r"at \S*lib\.rs:2")
        # Once the cache is gone the anchors are garbage too.
        shutil.rmtree(self.debug / "incremental")
        self.age()
        prune(self.target, True)
        self.assertEqual(self.objects(), before - stale)

    def test_a_rebuilt_binary_is_read_again(self):
        self.rebuild(["--test"], "app")
        self.age()
        prune(self.target, True)
        self.source.write_text("pub fn value() -> u32 { 4 }\n"
                               "#[test] fn fails() { assert_eq!(value(), 0); }\n")
        self.build(["--test"], "app")
        live = tool["debug_map"](str(self.deps / ("app-" + "0" * 16)))
        self.age()
        prune(self.target, True)
        own = {n for n in live if n.startswith("app-") and n.endswith(".rcgu.o")}
        self.assertTrue(own)
        self.assertTrue(own <= {o.name for o in self.objects()}, "a stale cached map was trusted")

    def test_library_objects_are_all_dead(self):
        self.rebuild(["--crate-type=rlib"], "dep")
        before = self.objects()
        self.assertTrue(before)
        self.age()
        prune(self.target, True)
        self.assert_only_cache_anchors_left(self.objects())
        self.assertLess(len(self.objects()), len(before))
        self.assertTrue((self.deps / ("libdep-" + "0" * 16 + ".rlib")).is_file())

    def test_recent_objects_survive(self):
        self.rebuild(["--crate-type=rlib"], "dep")
        before = self.objects()
        prune(self.target, True)
        self.assertEqual(self.objects(), before)


@unittest.skipUnless(sys.platform != "win32" and shutil.which("cargo"), "needs cargo on Unix")
class LiveBuildTest(unittest.TestCase):
    """A real cargo, so a change to the lock files it takes fails here."""

    def test_a_running_cargo_build_keeps_its_units_3976(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        root = Path(tmp.name).resolve()
        (root / "src").mkdir()
        (root / "Cargo.toml").write_text(
            '[package]\nname = "victim"\nversion = "0.0.0"\nedition = "2021"\n[workspace]\n')
        source = root / "src/lib.rs"
        source.write_text("pub fn f() {}\n")
        target = root / "target"
        log = root / "prune.log"
        # cargo runs this as RUSTC_WRAPPER: prune while the crate is compiling.
        wrapper = root / "wrapper.py"
        wrapper.write_text(f"""#!{sys.executable}
import os, subprocess, sys
if "src/lib.rs" in sys.argv:
    with open({str(log)!r}, "a") as log:
        subprocess.run([sys.executable, "-I", {str(Path(__file__).with_name("prune-target.py"))!r},
                        "--apply", "--target", {str(target)!r}], stdout=log, stderr=log, check=True)
os.execv(sys.argv[1], sys.argv[1:])
""")
        wrapper.chmod(0o755)
        env = dict(os.environ, CARGO_TARGET_DIR=str(target), RUSTC_WRAPPER=str(wrapper))
        build = ["cargo", "test", "--no-run", "--quiet", "--offline"]
        subprocess.run(build, cwd=root, env=env, check=True)
        # Everything looks unused for days, so only cargo's lock protects it.
        for path in target.rglob("*"):
            os.utime(path, (1, 1))
        source.write_text("pub fn f() {}  // changed\n")
        log.unlink()
        subprocess.run(build, cwd=root, env=env, check=True)
        lines = log.read_text().splitlines()
        self.assertTrue(lines)
        self.assertTrue(all(line.startswith("busy, skipped") for line in lines), lines)


if __name__ == "__main__":
    unittest.main()
