# Review of the live studio's project stage: WP-X12, WP-X6a, WP-X13

Reviewed 2026-12-31 against
[spec 3868](../3868-design-primitives.md) 0.18.2: 8.6, 8.7 and 12.2e.
Commits:

- WP-X12 (#4369): 67a716111, 816fdee5e
- WP-X6a (#4372): 83c2339a6
- WP-X13 (#4370): 33c257130, 84c6fa4f6, 1d88e681c, 10d6235c8, 0cf7246c7,
  9114c46e1

WP-X14 (#4371, UI-15), WP-X6b (#4082) and WP-X9 (#4085) aren't built and
aren't part of this review.

**Verdict: ready.** The review found four bugs that no package's own tests
could see, because none of them ran the studio in a browser. All four are
fixed here, each with a test. One of them was a blocker: the **Build** button
was never on screen. One small gap is left as WP-R14 (#4393), which doesn't
hold back the release.

## Conformance

### Business rules

| ID | Verdict | Note |
|---|---|---|
| BR-8 | Met | T-35 presses a hand-written counter in a frame and it counts. T-36 for what crosses to the wrapper |
| BR-9 | Met | One box, in design-live. T-31 checks the interpreter, a studio frame and the host's still page |
| BR-10 | Met | `native_nodes()` reads the linked previews. `/live/project` sends both catalogs |
| BR-11 | Met | T-32, T-33, and T-35 counts the builds: a wrapper edit adds none |
| BR-12 | Met, with a limit | "Behind", and which component holds an old copy. See Limits for the holders it can't name |
| BR-13 | Met after fix | The server was right (T-34). The page never showed the offer: finding 1 |
| BR-14 | Met after fixes | Findings 2 and 4. A failed build keeps the last renderer (T-34) |
| BR-15 | Met | Both pages are put together from the same head. T-34 compares the policy |

### Use cases

| ID | Verdict | Note |
|---|---|---|
| UC-1 | Met after fix | Finding 1. T-35 goes from the box, through **Build**, to a counter that works. Two clicks, a missing command and a missing web target: T-34 |
| UC-2 | Partial | A changed text, sheet or prop, or a node added after the component, keeps its state (finding 3, fixed). A node added above it doesn't: finding 5, WP-R14 |
| UC-3 | Met | T-35: one build, and the wrapper's props are kept. A save during a build: T-34 |
| UC-4 | Met | T-34. Seen in the browser too: an E0277 with its file and line, the old frames still drawing |
| UC-5 | Met | T-34 asks for one build per digest |
| UC-6 | Met | `vocabulary` marks "draws" or "box" |
| UC-7 | Met | T-33 |
| UC-8 | Met after fix | Finding 2. T-35 covers a panic in the body and one at mount, **Try again** with the bug still there, and **Try again** once it is mended |

### Data and API

| ID | Verdict | Note |
|---|---|---|
| S-10, S-11 | Met | |
| API-1, API-2 | Met | `placed_by` was approved in 0.18.2 |
| API-3 | Met | |
| API-4 | Met after fix | `on_native` wasn't told about a component's mount (finding 2). The spec says it since 0.18.3 |
| API-5 | Met | The upload token, the `Origin` check, the 400, 403 and 404 answers, and a path that climbs out of a build's folder were checked |
| API-6 | Met | |

### Tests

| ID | Verdict | Note |
|---|---|---|
| T-31 | Met | `native_box.rs`, `preview/src/v3/tests.rs`, `design/host/tests/format3.rs` |
| T-32 | Met | A case for each row of 8.7's table |
| T-33 | Met | |
| T-34 | Met | Seven tests. They drive the server, and the page's states only as a model, which is how finding 1 got through |
| T-35 | Written here | `t35_a_projects_own_components_draw_and_build_again_in_the_studio`. Ignored by default, as the other Chromium tests are |
| T-36 | Met | On the host and in headless wasm |

### Work packages, decisions and UI

| ID | Verdict | Note |
|---|---|---|
| WP-X12, WP-X6a, WP-X13 | Met | Every "done when" holds. Files outside Owns were approved in 0.18.1 and 0.18.2 |
| D-89, D-90, D-91, D-93, D-94 | Met | |
| D-92 | Met | WP-X6a has its two points. WP-X6b keeps the rest |
| D-95 | Met | design-preview is ready for its first publish: see Release levels |
| UI-13 | Met | No compiler runs on a save of a declarative file |
| UI-15 | Pending | WP-X14. The states show as plain text with one button, as agreed |

## Findings

1. **High, fixed. The offer to build was never on screen.**
   `studio/src/stage.rs`. The notice with **Build** sat in
   `if matches!(s.stage(), Stage::Frames { .. })`. `ui!` can't see a signal
   read inside `matches!`, so it took the condition for a plain value and
   asked once, before any design was open. UC-1 couldn't start. The condition
   is now `s.shows_frames()`. Test:
   `regression_the_offer_to_build_shows_over_the_frames`, and T-35.
2. **High, fixed. A component that panics as it mounts blanked the frames for
   good.** `live/src/v3/native.rs`. A component's effects and reactive text
   first run when it mounts, after `Host::on_native` was told the node was
   done. The error named no component, so nothing was boxed. Every frame went
   blank and stayed so on later saves. `on_native` is now told the path again
   while the node mounts. Test:
   `regression_a_native_node_that_fails_as_it_mounts_is_named`, and T-35.
3. **Medium, fixed. Adding a node beside a hand-written component reset it.**
   `live/src/v3/build.rs`. A list of children was rebuilt whole when a node
   joined or left it, so a counter at 1 went back to 0 (UC-2). A node added
   at the root of a definition wasn't drawn at all until the design was
   opened again; that was so before these packages. Children are now matched
   by id. Test: `regression_a_node_added_beside_a_component_keeps_its_state`,
   and T-35.
4. **Low, fixed. After a panic with nobody to blame, saves went to dead
   frames.** `studio/src/shell.rs`. A panic in a press handler names no
   component. The page showed the message, then kept sending saves to frames
   that could no longer draw. The next save now loads new ones. Test:
   `regression_the_save_after_a_panic_loads_new_frames`.
5. **Low, WP-R14. A node added above a hand-written component still resets
   it.** `runtime/macros-declarative/src/body.rs`, `id`. Ids are counted from
   the top of the body, so every later one moves.

## Limits

Left as they are. The first three are by reading, not run.

- If `cargo metadata` fails when the server first looks, it doesn't find the
  builds on disk until a click or a restart.
- `placed_by` finds a holder through its own body and the functions of its
  file. One that writes `BadgeProps { … }` out, or places the component
  through another file, isn't named as holding an old copy.
- The generated crate takes the project's `register_scene_extensions`, but
  not a `[patch]` in its workspace.
- A panic in a press handler or a later effect gets a message and no box,
  since nothing says which component it came from.
- After "can't be built here", the page keeps saying so until **Try again** is
  pressed.
- A node added inside an `if` or `match` arm, or to a slot, still rebuilds the
  other nodes of that list.

## Verification

Run once on 2026-12-31, on a snapshot of 9114c46e1 plus this review's changes,
since other sessions were editing the shared tree.

| What | Result |
|---|---|
| runtime-macros-parse, runtime-macros-expand, catalog-scan, design-source, design-model | 619 passed |
| runtime-vocabulary with `previews` | 1211 passed, 7 failed: the compile-fail suites, all from how the run was set up |
| Those seven again | passed. Six couldn't see the `idealyst` registry from a target directory outside the workspace. The seventh, `declarative_compile_fail`, must be built without `previews` |
| runtime-core with `previews` and `robot` | 49 passed |
| design-live | 61 passed; the mount benchmark not run |
| design-host, design-codegen | 51 passed, 1 ignored |
| design-mcp | 96 passed |
| design-mcp's Chromium tests, headless, on a freshly packaged studio | 8 passed, T-35 among them. T-35 builds the project renderer with the real `idealyst` 3.15.0 command |
| design-preview, design-studio | 139 passed |
| design-live's `native_wrapper` in headless wasm | 6 passed |
| `cargo check` of design-preview and design-studio for wasm32 | passed |
| `lint_project` on design-studio and design-live | clean, and nothing new in 30 older warnings in the interpreter and its tests |
| design-live, design-preview and design-studio again, on master at f77a9ea35 plus these changes | 200 passed |

Not run: a real registry build of the project renderer, which needs
design-source and design-preview to be published. T-35 builds against this
checkout.

## Release levels

| Crate | Now | Level | Why |
|---|---|---|---|
| runtime-vocabulary | 19.1.0 | major | `HandlerResolver`'s signature and `Adapter`'s new fields. A second resolver type beside the old one would have been additive, but gains nothing: #4302 and #4347 already make this release a major |
| runtime-core | 18.0.0 | major | It re-exports runtime-vocabulary |
| runtime-macros-expand | 12.0.1 | **major**, not minor | Its output names `Adapter::with_handler` and `__probe` types that only the new runtime-vocabulary has |
| runtime-macros | 12.0.0 | major | It carries that output |
| runtime-macros-parse | 3.0.0 | minor | A new module |
| catalog-scan | 15.0.0 | **major**, not minor | `plan::Graph` is a plain public struct and gains two fields |
| design-live | 5.0.0 | **major**, not minor | `Host` gains public fields. WP-Z's removals make it one anyway |
| design-model | 7.0.1 | major | This work alone is minor. WP-Z and #4320 make it a major |
| design-host | 7.0.0 | major | It follows design-live and design-model |
| design-mcp | 6.1.0 | major | `Host::request` and `rust::by_namespace` |
| design-source | 1.0.0 | first publish | Not on the registry |
| design-preview | 1.5.2 | first publish | Not on the registry |

Publish design-source, then design-mcp, then design-preview, which has
design-mcp as a dev-dependency. `cargo package -p design-preview` lists every
file the crate needs and stops only because design-source isn't on the
registry yet, so its build from the package is still unchecked. Try that once
design-source is up.

## Rework

WP-R14 (#4393), in section 12.2e: keep a hand-written component's state when
a node is added above it. Size S.

## Spec changes needed

Made in 0.18.3: API-4's text for `on_native`, the status rows and WP-R14. No
rule changed.
