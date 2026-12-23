# Keeping workspace test builds bounded

Group compatible tests in one invocation, for example
`cargo test -p charts -p table`. Qualify package features such as
`--features render-wgpu/headless`. Keep tests that rely on a minimal or
isolated feature set separate.

## Pruning local debug artifacts

Run `python3 -I scripts/prune-target.py` for a dry run on Unix.
Use `python3 -I scripts/prune-target.py --apply` during an idle period to
remove the listed volume of superseded units. The default is this checkout's
`target/debug`. Pass `--target PATH` for another Cargo target root.
A busy profile is skipped. The script holds Cargo's build, artifact and
legacy profile locks while scanning and deleting, so a build starting
during a prune may have to wait. Cargo releases those locks before running
tests and doctests, which can still use the compiled artifacts.

## Deleting anything else in a target

Anything that deletes in a Cargo target has to hold the profile's three lock
files (`.cargo-lock`, `.cargo-build-lock`, `.cargo-artifact-lock`) for the
whole scan and delete. Checking for a running `cargo` or `rustc` process first
is not enough: a build can start right after the check, or between two steps of
a multi-command check.

`cargo sweep` takes none of these locks, so run it only from a caller that
holds them. Unlocked, it can delete the fingerprint directory of a unit cargo
has planned or is compiling, and the build fails with
``failed to write `target/debug/.fingerprint/<unit>/…`: No such file or directory``.
It decides what to keep before deleting `deps`, and removes the fingerprint
directories last, so a unit created during a long sweep is deleted too. It
also judges age by access time alone, which rewriting a file does not refresh.

The script keeps the most recently completed hash for each package,
target, path, profile, compiler, compile kind, rustflags and direct feature
set and dependency fingerprint set. Cargo's dependency fingerprints capture
transitive feature differences, so each such graph keeps its own hash.
A unit is also kept if any of its output or fingerprint files has a
modification or access timestamp within the last three hours. Access tracking
depends on the filesystem and mount options.

The sweep covers recognized hashed outputs under `deps` and their
corresponding fingerprints. A cache under `incremental` is eligible when
hard-linked object files tie every session to discarded hashes, its directory
mtime is older than three hours, and its files have aged out of the same
modification and access window.
Unknown formats, unlinked caches and working sessions stay. Release,
cross-target and wrapper outputs are outside this sweep.

The size estimate counts allocated file blocks once per inode and excludes
files with surviving hard links. Snapshots, clones and concurrent writes
elsewhere can change the observed free-space delta. Run
`python3 scripts/test_prune_target.py` to exercise the policy on fixtures.

## Dead codegen objects (macOS)

With `split-debuginfo = "unpacked"`, a binary's DWARF stays in the
`.rcgu.o` files it was linked from, named in its debug map (`nm -ap`, the
`OSO` entries). rustc names each compile's objects with a fresh suffix and
never removes the earlier ones, so every rebuild leaves a set behind. A
library's objects are also members of its rlib, which is what a dependent
binary's debug map names, so its loose copies are read by nothing.

The script reads the debug map of every executable and dylib in the profile
and deletes the objects in `deps` and `examples` that none of them names and
that are older than the three-hour window. So every binary on disk keeps
file:line in its backtraces. If any map cannot be read, no object is
deleted. Where a dead object is also hard-linked from `incremental` and no
live name shares it, one name stays until that cache is gone, because it is
what ties the cache to its unit.

Reading a few thousand binaries takes minutes, so each map is cached in
`target/debug/.prune-debug-maps.json` under the binary's inode, size and
modification time, and the cache is filled before the locks are taken.
Reading a new binary can refresh its access time, which keeps its unit for
one more window.

## CLI builds

[Native wrapper retention](registry.md#generated-wrappers),
[web cache limits](hot-reload.md) and [Robot teardown](robot.md) apply
independently of this workspace script.
