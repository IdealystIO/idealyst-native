#!/usr/bin/env python3
"""Trim superseded Cargo debug units on an idle Unix checkout. Dry run by default."""

import argparse
import collections
from contextlib import ExitStack
import fcntl
import json
from pathlib import Path
import re
import shutil
import time

UNIT = re.compile(r"(.+)-([0-9a-f]{16})")
ARTIFACT = re.compile(r"([\w-]+)-([0-9a-f]{16})(?:\.(?:d|rlib|rmeta|dylib|so|a|exe|[a-z0-9.]+\.rcgu\.o))?")
KIND = re.compile(r"(?:test-integration-test|test-lib|test-bin|lib|bin)-([\w-]+)\.json")
RECENT_SECONDS = 3 * 3600  # Match disk-guard's incremental retention window.


def recent(stat, cutoff):
    return max(stat.st_mtime, stat.st_atime) >= cutoff


def units(debug, cutoff):
    groups = collections.defaultdict(list)
    for folder in (debug / ".fingerprint").iterdir():
        match = UNIT.fullmatch(folder.name)
        if not match or folder.is_symlink() or not folder.is_dir():
            continue
        files = [f for f in folder.iterdir() if KIND.fullmatch(f.name)]
        if len(files) != 1 or files[0].is_symlink():
            continue
        file = files[0]
        stamp = file.with_suffix("")
        if stamp.is_symlink() or not stamp.is_file() or not stamp.stat().st_size:
            continue  # an interrupted compile can leave its previous JSON
        try:
            # Snapshot access time before reading the fingerprint ourselves.
            fingerprint_recent = recent(file.stat(), cutoff)
            data = json.loads(file.read_bytes())
            # Each dependency entry includes its transitive fingerprint.
            # Matching only package IDs would merge distinct feature graphs.
            deps = tuple(sorted(tuple(dep) for dep in data["deps"]))
            key = (match[1], file.name, data["target"], data["path"], data["profile"],
                   data["rustc"], tuple(sorted(json.loads(data["features"]))),
                   tuple(data["rustflags"]), data["compile_kind"], deps)
            groups[key].append((stamp.stat().st_mtime_ns, folder, match[2], fingerprint_recent))
        except (ValueError, KeyError, TypeError):
            continue
    return groups


def inode(stat):
    return stat.st_dev, stat.st_ino


def plan(debug):
    cutoff = time.time() - RECENT_SECONDS
    outputs = collections.defaultdict(list)
    links = collections.defaultdict(set)
    for file in (debug / "deps").iterdir():
        m = ARTIFACT.fullmatch(file.name)
        if not m or file.is_symlink() or not file.is_file():
            continue
        outputs[m[2]].append(file)
        if file.suffix == ".o":
            links[inode(file.stat())].add(m[2])

    stale = set()
    paths = []
    for key, group in units(debug, cutoff).items():
        crate = KIND.fullmatch(key[1])[1].replace("-", "_")
        # Do not let an orphan fingerprint supersede a complete build.
        valid = []
        for entry in group:
            files = outputs[entry[2]]
            if not files or any(ARTIFACT.fullmatch(f.name)[1] not in (crate, "lib" + crate) for f in files):
                continue
            if any(f.suffix not in (".o", ".d") for f in files):
                valid.append(entry)
        for _, folder, h, fingerprint_recent in sorted(valid, reverse=True)[1:]:
            # Cargo releases its profile locks before launching doctests.
            if fingerprint_recent or any(recent(f.lstat(), cutoff) for f in outputs[h]):
                continue
            fingerprint = folder / key[1]
            if any(recent(f.lstat(), cutoff) for f in folder.rglob("*")
                   if f != fingerprint and not f.is_dir()):
                continue
            stale.add(h)
            paths.extend(outputs[h])
            paths.append(folder)

    # rustc names caches by stable crate ID, not Cargo hash. Only retire
    # caches proven to belong to discarded units by hard-linked objects.
    caches = 0
    inc = debug / "incremental"
    if stale and inc.is_dir():
        for cache in inc.iterdir():
            if cache.is_symlink() or not cache.is_dir() or not re.fullmatch(r"\w+-[a-z0-9]+", cache.name):
                continue
            owners = set()
            sessions = [d for d in cache.iterdir() if d.is_dir()]
            for session in sessions:
                if session.is_symlink() or not session.name.startswith("s-") or session.name.endswith("-working"):
                    break
                hashes = set()
                for obj in session.iterdir():
                    if obj.suffix == ".o" and not obj.is_symlink():
                        hashes.update(links.get(inode(obj.stat()), ()))
                if not hashes:
                    break
                owners.update(hashes)
            else:
                if (owners and owners <= stale and cache.stat().st_mtime < cutoff
                        and not any(recent(f.lstat(), cutoff) for f in cache.rglob("*")
                                    if not f.is_dir())):
                    paths.append(cache)
                    caches += 1
    return paths, len(stale), caches


def reclaimable(paths):
    # Count allocated blocks once and only if the last hard link goes.
    links = {}
    total = 0
    for path in paths:
        for f in path.rglob("*") if path.is_dir() else (path,):
            s = f.lstat()
            left = links.get(inode(s), s.st_nlink) - 1
            if left == 0:
                total += s.st_blocks * 512
                links.pop(inode(s), None)
            else:
                links[inode(s)] = left
    return total


def prune(target, apply=False):
    debug = target / "debug"
    for p in (target, debug, debug / ".fingerprint", debug / "deps", debug / "incremental"):
        if p.is_symlink():
            raise ValueError(f"refusing symlink {p}")
    with ExitStack() as stack:
        for name in (".cargo-lock", ".cargo-build-lock", ".cargo-artifact-lock"):
            path = debug / name
            if path.is_symlink():
                raise ValueError(f"refusing symlink {path}")
            file = stack.enter_context(path.open("a+b"))
            try:
                fcntl.flock(file, fcntl.LOCK_EX | fcntl.LOCK_NB)
            except BlockingIOError:
                print(f"busy, skipped {debug}")
                return None
        paths, hashes, caches = plan(debug)
        size = reclaimable(paths)
        if apply:
            for path in paths:
                if path.is_dir():
                    shutil.rmtree(path)
                else:
                    path.unlink()
        print(f"{'removed' if apply else 'would remove'} {hashes} units, {caches} incremental caches, "
              f"{size / 2**30:.3f} GiB of file blocks")
        return hashes, caches


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--target", type=Path, default=Path(__file__).resolve().parents[1] / "target")
    parser.add_argument("--apply", action="store_true")
    args = parser.parse_args()
    prune(args.target, args.apply)
