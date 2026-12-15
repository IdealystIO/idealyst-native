# Keeping workspace test builds bounded

Group compatible tests in one invocation, for example
`cargo test -p charts -p table`. Qualify package features such as
`--features render-wgpu/headless`. Keep tests that rely on a minimal or
isolated feature set separate.

## Pruning local debug artifacts

Run `python3 scripts/prune-target.py` for a dry run on Unix.
Use `python3 scripts/prune-target.py --apply` during an idle period to
remove the listed volume of superseded units. The default is this checkout's
`target/debug`. Pass `--target PATH` for another Cargo target root.
A busy profile is skipped. The script holds Cargo's build, artifact and
legacy profile locks while scanning and deleting, so a build starting
during a prune may have to wait.

The script keeps the most recently completed hash for each package,
target, path, profile, compiler, compile kind, rustflags and direct feature
set. Different transitive dependency graphs can give the same direct
features different hashes. Cargo may recompile those dependencies on
the next switch. Only recognized hashed outputs under `deps` and their
corresponding fingerprints are removed. A cache under `incremental` goes
only if hard-linked object files tie every session to discarded hashes.
Unknown formats, unlinked caches and working sessions stay. Release,
cross-target and wrapper outputs are outside this sweep.

The size estimate counts allocated file blocks once per inode and excludes
files with surviving hard links. Snapshots, clones and concurrent writes
elsewhere can change the observed free-space delta. Run
`python3 scripts/test_prune_target.py` to exercise the policy on fixtures.

## CLI builds

[Native wrapper retention](registry.md#generated-wrappers),
[web cache limits](hot-reload.md) and [Robot teardown](robot.md) apply
independently of this workspace script.
