#!/usr/bin/env python3
"""Trim superseded Cargo debug units and dead codegen objects on an idle Unix
checkout. Dry run by default."""

import argparse
import collections
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack
import fcntl
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import time

UNIT = re.compile(r"(.+)-([0-9a-f]{16})")
ARTIFACT = re.compile(r"([\w-]+)-([0-9a-f]{16})(?:\.(?:d|rlib|rmeta|dylib|so|a|exe|[a-z0-9.]+\.rcgu\.o))?")
KIND = re.compile(r"(?:test-integration-test|test-lib|test-bin|lib|bin)-([\w-]+)\.json")
RECENT_SECONDS = 3 * 3600  # Match disk-guard's incremental retention window.
CODEGEN_OBJECT = ".rcgu.o"
DEBUG_MAP_CACHE = ".prune-debug-maps.json"
MACHO_MAGIC = (b"\xcf\xfa\xed\xfe", b"\xca\xfe\xba\xbe")  # thin 64-bit, universal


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


def linked_images(debug):
    """The Mach-O executables and dylibs cargo linked into this profile."""
    folders = [debug, debug / "deps", debug / "examples"]
    build = debug / "build"
    if build.is_dir():
        folders += [d for d in build.iterdir() if d.is_dir() and not d.is_symlink()]
    seen = set()
    for folder in folders:
        if not folder.is_dir():
            continue
        for entry in os.scandir(folder):
            # Images have no extension, or are dylibs.
            if ("." in entry.name and not entry.name.endswith(".dylib")) or not entry.is_file(follow_symlinks=False):
                continue
            s = entry.stat(follow_symlinks=False)
            if (s.st_dev, s.st_ino) in seen:
                continue
            seen.add((s.st_dev, s.st_ino))
            with open(entry.path, "rb") as f:
                if f.read(4) in MACHO_MAGIC:
                    yield entry.path


def debug_map(image):
    """The loose objects `image`'s debug map (its OSO stabs) reads DWARF from.

    Rlib members (`lib.rlib(unit.rcgu.o)`) are left out.
    """
    out = subprocess.run(["nm", "-ap", image], capture_output=True, check=True).stdout
    return {os.path.basename(line.split(b" OSO ", 1)[1].decode(errors="surrogateescape"))
            for line in out.splitlines()
            if b" OSO " in line and line.endswith(CODEGEN_OBJECT.encode())}


def live_objects(debug):
    """The object names every linked image's debug map reads.

    Reading a few thousand binaries takes minutes, so each map is kept in
    `DEBUG_MAP_CACHE` under its image's inode, size and modification time.
    """
    cache_path = debug / DEBUG_MAP_CACHE
    try:
        cached = json.loads(cache_path.read_bytes())
    except (OSError, ValueError):
        cached = {}

    def read(image):
        s = os.stat(image)
        key = [s.st_ino, s.st_size, s.st_mtime_ns]
        entry = cached.get(image)
        if not entry or entry[0] != key:
            entry = [key, sorted(debug_map(image))]
        return image, entry

    with ThreadPoolExecutor(4) as pool:
        maps = dict(pool.map(read, linked_images(debug)))
    if maps != cached:
        temporary = cache_path.with_name(f"{DEBUG_MAP_CACHE}.{os.getpid()}")
        temporary.write_text(json.dumps(maps))
        temporary.replace(cache_path)
    return set().union(*(names for _, names in maps.values()))


def dead_objects(debug):
    """Codegen objects in `deps` and `examples` that no linked image reads.

    With `split-debuginfo = "unpacked"` on macOS a binary's DWARF stays in the
    objects it was linked from, named in its debug map. rustc gives every
    compile's objects a fresh suffix and never removes the previous ones, so
    each rebuild leaves a whole set behind. A library's objects are also
    members of its rlib, which is what a debug map names for a dependency.

    Deleting an object a map names would cost that binary its file:line
    backtraces, so every image is read, and if one cannot be read no object
    is deleted. Recently used objects stay: cargo drops its locks before
    doctests run.

    Units a compile reused are hard links into the incremental cache. Where
    every name an inode has here is dead, one stays, so `plan` can still tell
    which unit that cache belongs to; it goes once the cache has.
    """
    if sys.platform != "darwin":
        return []  # ELF keeps split DWARF in .dwo files, which have no debug map.
    cutoff = time.time() - RECENT_SECONDS
    objects = []
    for folder in (debug / "deps", debug / "examples"):
        if folder.is_dir() and not folder.is_symlink():
            objects += [(e.name, Path(e.path), e.stat(follow_symlinks=False)) for e in os.scandir(folder)
                        if e.name.endswith(CODEGEN_OBJECT) and e.is_file(follow_symlinks=False)]
    if not objects:
        return []
    try:
        live = live_objects(debug)
    except (OSError, subprocess.CalledProcessError) as error:
        print(f"kept every codegen object, unreadable debug map: {error}")
        return []
    here = collections.Counter(inode(stat) for _, _, stat in objects)
    anchored = {inode(stat) for name, _, stat in objects if name in live}
    dead = []
    for name, path, stat in sorted(objects, key=lambda o: o[0]):
        if name in live:
            continue
        key = inode(stat)
        if stat.st_nlink > here[key] and key not in anchored:
            anchored.add(key)
        elif not recent(stat, cutoff):
            dead.append(path)
    return dead


def prune(target, apply=False):
    debug = target / "debug"
    for p in (target, debug, debug / ".fingerprint", debug / "deps", debug / "incremental"):
        if p.is_symlink():
            raise ValueError(f"refusing symlink {p}")
    if sys.platform == "darwin":
        # Fill the debug map cache before taking the locks, so a build waits
        # only while images written since are read. One being linked now may
        # not parse; the pass under the locks decides.
        try:
            live_objects(debug)
        except (OSError, subprocess.CalledProcessError):
            pass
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
        planned = set(paths)
        objects = [o for o in dead_objects(debug) if o not in planned]
        paths += objects
        size = reclaimable(paths)
        if apply:
            for path in paths:
                if path.is_dir():
                    shutil.rmtree(path)
                else:
                    path.unlink()
        print(f"{'removed' if apply else 'would remove'} {hashes} units, {caches} incremental caches, "
              f"{len(objects)} dead objects, {size / 2**30:.3f} GiB of file blocks")
        return hashes, caches


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--target", type=Path, default=Path(__file__).resolve().parents[1] / "target")
    parser.add_argument("--apply", action="store_true")
    args = parser.parse_args()
    prune(args.target, args.apply)
