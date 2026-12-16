# idealyst-native

Numbered rules cited in source comments apply here and in the linked guides.

## Working in the shared tree

- **§0** Never use `git stash` in any form. Inspect diffs and history to check for pre-existing failures. If stashing seems unavoidable, stop and ask first.
- Shared-tree builds reuse the main `target/`. Check for active Cargo and rustc processes first. Keep probe builds under `/tmp` and remove them afterwards.
- **§1** Run relevant tests. Add coverage for changed behavior, especially runtime architecture and the wire protocol. Combine related packages in one `cargo test -p a -p b` unless testing feature isolation.
- **§2** Ship documentation with each feature or behavior change. Update every affected reference, including idea-ui docs here. If you suspect drift, run the relevant [audit](.claude/commands/audit.md).
- **§2a** Explain current contracts, invariants and the failures guards prevent. Keep history in git. Remove stale references and put facts directly in the code instead of citing private notes.
- **§4** Finish everything needed for correctness and completeness in the same change. Explain genuine scope limits.
- **§5** Justify low-level choices and verify them on the affected platforms. Document subtle constraints at the implementation and report the evidence.
- **§8** Reproduce each bug deterministically. Include a regression test named after the bug that fails before the fix and passes after. When direct platform testing is impractical, cover the closest reachable path with an integration test, snapshot or scripted reproduction and comment why.

## Framework rules

- **§3** Reserve the builtin vocabulary for fundamental primitives. Compose widgets in libraries. Register new peripheral payloads through the [scene Registry](docs/runtime-extensions.md).
- **§6** Measure hot paths with [PhaseTimer and debug-stats](.claude/skills/profiling/SKILL.md). Disable instrumentation for reported benchmarks.
- **§7** Keep observable behavior uniform across backends. Fix the responsible layer. Never compensate at call sites with platform-specific tweaks.
- **§7a** Implement each OS service once in its SDK. Backends own rendering, windows, layout and input. See [backend architecture](docs/backend-architecture.md).
- **§9** Follow [idealyst-components §§9.1–9.7](.claude/skills/idealyst-components/SKILL.md) for new and edited components. Bring components in touched files up to standard and leave unrelated files alone. Apps must be able to replace all visible and accessibility text in components and SDKs.
