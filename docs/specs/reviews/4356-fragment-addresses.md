# Review of fragment addresses (#4356), WP-8

Reviewed 2026-12-31 against
[spec 4302](../4302-adaptive-presentation.md) 0.8.1. Commit: b57949a62.

**Verdict: ready, apart from the device checks.** The review found eight bugs
in what the address says, or in what a link opens. All are fixed here, each
with a test that fails on b57949a62. It also found one older bug outside WP-8,
where a style sheet could draw with another sheet's rules. That is fixed too.
There is one rework package, WP-R1 (#4385), and it doesn't hold the release.

## Conformance

### Business rules

| ID | Verdict | Note |
|---|---|---|
| BR-35 | Met after fixes | T-36, T-37, T-41. Findings 1, 3 and 7: the part a nested navigator shows was missing |
| BR-36 | Met after fix | T-38. Finding 6: `/:slug` in a stack under the index screen |
| BR-37 | Met after fixes | T-37. Findings 1, 2 and 5 |
| BR-38 | Met after fix | T-38, `an_own_path_is_rewritten_into_the_fragment`. Finding 7 |
| BR-39 | Met after fix | T-41. Finding 2: a link into an unmounted tab added too few entries on the web |
| BR-40 | Met after fix | T-40, T-28. Finding 8, second point: the address named a default that wasn't showing |
| BR-41 | Met | T-42 |
| BR-42 | Met after fixes | T-39. Finding 8 |

### Use cases

| ID | Verdict | Note |
|---|---|---|
| UC-14 | Partial | Tested before in 4340. The app's Back is right. The browser's Back from a cold link closes Settings: WP-R1 |
| UC-15 | Met | T-41 |
| UC-16 | Met after fix | T-37 and finding 1. On a phone: device session |
| UC-17 | Met | T-38 |
| UC-18 | Met | T-39 |

### Data and API

| ID | Verdict | Note |
|---|---|---|
| DB-7 | Met | Codec 38, with its line. T-43 |
| API-15 | Met | The panic and the release fallback are both there |
| API-16 | Met | T-40 |
| API-17 | Met, with extras | Listed under Extras. The spec names them since 0.8.2 |
| API-18 | Met | |
| API-19 | Met | Asserted by T-37 and T-38 |

### Tests

| ID | Verdict | Note |
|---|---|---|
| T-36 | Met | `nav_address.rs` |
| T-37 | Met | `a_fragment_link_opens_its_screen_over_the_page`. Its opener is the root stack, which is always mounted. Findings 2 and 5 are about one inside a tab |
| T-38 | Met | Its `/:slug` route is the root's own. Finding 6 is the nested case |
| T-39 | Met | `nav_anchors.rs`. Existing tests unchanged |
| T-40 | Met | Three tests |
| T-41 | Met | Two browser tests |
| T-42 | Met | `an_adaptive_screen_in_the_fragment_opens_over_the_adopted_page` |
| T-43 | Met | `a_remote_stacks_addresses_are_the_native_ones` |
| T-12, T-13, T-28, T-34, T-35 | Met | Steps unchanged, addresses in the new form |
| T-32 | Not run | Device session |

### Work package, decisions and section 6

| ID | Verdict | Note |
|---|---|---|
| WP-8 | Met | One file outside Owns: `crates/streaming/spike/remoteattr/src/lib.rs`, T-43's bundle, approved |
| D-27 to D-33 | Met | |
| Section 6 | Met after fix | `deep-links.md` still said only the root navigator writes entries |

### Extras

| What | Verdict |
|---|---|
| `nav_url_sync::covered_screen_stays` | Keep. `back_leaves` puts a detail in its list's place, and the web needs to know whether the page beneath is the covered screen or the one under it. Nothing in the command says so |
| The web URL provider passes the launch query to the first screen | Keep. Without it a cold `/files?sort=name#settings/profile` opens Files unsorted, which breaks UC-15's reload. The server already renders with the query it is given |
| `tree` and `default_detail` on `NavSyncRegistration`, `default_address` and `opened` on `UrlSyncService` | Keep. A page change needs to know whether the opener encloses the navigator that moved, and a first visit whose stack opens a frame late needs to say so |

## Findings

All fixed here, on the shared path rather than per backend.

1. **High. A first visit lost the category from the address.**
   `newcore_url_sync.rs`, `opened`. Open `/projects?sort=name#settings/security`
   cold: Security shows, and the address becomes `#settings`. A reload, or the
   link copied from the bar, gives another screen. The opener wrote only its
   own part. Test:
   `regression_a_first_visit_keeps_the_category_in_the_address`.
2. **High. A link into a tab not yet mounted.** `navigator.rs`, `route_live`.
   Follow `/files#files/7` from another tab, with Files never shown.
   - Without URL sync only the list opened: the command that mounts the tab
     passed on nothing, because no path was left.
   - On the web the file opened off the live address, so it had no entry of its
     own. Closing it went back past the page and wrote over the entry there.
     After a reload the same happened for every link, since "this document was
     reloaded" was asked instead of "is this the launch".

   Tests: `regression_a_link_into_a_tab_not_yet_mounted_opens_its_adaptive_screen`
   and `regression_a_link_into_a_tab_not_yet_mounted_adds_an_entry`.
3. **Medium. A warm link left the address short.** `newcore_url_sync.rs`,
   `register`. `/projects#settings/security` followed in the running app shows
   Security under `#settings`. The parent writes its own part, and the
   navigator it mounts never said what it shows. By reading, this is older than
   WP-8 for plain nested stacks. The fix covers both. Test:
   `regression_a_link_names_the_screen_a_mounting_navigator_shows`.
4. **Medium. A plain link to the page beneath did nothing.** `navigator.rs`,
   `route_live`. With project 42 open over Projects, follow `/projects`. The
   link was compared with the page under the fragment, counted as reached, and
   42 stayed. That comparison is only for a link that then opens a screen in
   the fragment. Test:
   `regression_a_plain_link_under_an_adaptive_screen_shows_its_page`.
5. **Medium. A launch fragment didn't wait for a late stack on native.**
   `navigator.rs`, `hold_unreached_launch`. The page's path was reached, so its
   unopened fragment was dropped before the stack that shows it had mounted,
   which is after its data loads. Test:
   `regression_a_launch_fragment_waits_for_a_stack_that_mounts_late`.
6. **Medium. An anchor opened a `/:slug` screen.** `navigator.rs`,
   `begins_with_param`. A stack in the root's index screen has the base `/`,
   not an empty one, so `/#team` opened `/team`. Test:
   `regression_an_anchor_is_no_screen_of_a_slug_route_under_the_index`.
7. **Medium. An own path two adaptive screens deep stayed a path.**
   `newcore_url_sync.rs`, `seed_history`. In a tab, a cold `/files/7/log` wasn't
   rewritten, and a pop gave `/files/7/log#files/7`. Test:
   `regression_an_own_path_two_adaptive_screens_deep_is_rewritten`.
8. **Medium. Three smaller ways the address and the screen disagreed.**
   - Two plain anchor links in a row inside Settings: the second dropped
     Settings from the address. Test:
     `regression_a_second_plain_anchor_keeps_the_adaptive_screen`.
   - Security picked over the default, the window made narrow, then Back: the
     list shows, and the address named General. Test:
     `regression_back_to_the_list_on_a_narrow_window_names_the_list`.
   - An address edited to `/files#intro` from another page: taken for an anchor
     on this page, so nothing moved. This reached apps that present nothing.
     Test: `regression_an_anchor_on_another_page_goes_to_the_page`.

**A stale test.** `recipes-check/tests/settings_web.rs` still expected
`/settings` in the path, and failed. Only its expected addresses changed.

**Outside WP-8, High. A style sheet could resolve to a dropped sheet's rules.**
`crates/runtime/shared/src/style.rs`, `RESOLUTION_CACHE`. The cache is keyed by
the sheet's address, and nothing removes a sheet's entries when it is dropped.
A new sheet built at that address, with the same variants and overrides, got
the old one's style. It showed up here as a radio's row drawn as an 18 px white
dot once the browser suite had grown. Any app that builds sheets while it runs
can meet it. Each entry now holds the address. Test:
`regression_a_sheet_at_a_dropped_sheets_address_resolves_its_own_rules`.

## The three test failures in the brief

| Test | Cause |
|---|---|
| `drill_sheet_tests` in a full browser run | Neither WP-8 nor #4365. Two keyboard tests ended with the keyboard still reported as open, so the sheet kept above it: 276 px of 600, not 444. A second cause is the runner's log, whose long lines give the shared page a scrollbar. Fixed in the tests |
| `regression_a_bundles_invalid_requests_stop_it_not_the_app` | It passes: 5 runs alone, and once in the full `stream-spike` run. Not reproduced, so its cause isn't known. Nothing WP-8 changed is on its path, by reading |
| `every_idea_ui_component_s_props_cross_from_a_bundle` | Not touched, still fails. #4315 |

## Limits

Left as they are.

- **Browser Back inside a cold nested stack**: WP-R1.
- **A plain link while Settings is open** puts a second copy of the page on top
  and leaves Settings beneath, as a link does over any pushed screen. BR-37 says
  so since 0.8.2. Closing Settings instead would be a new rule.
- **Jumping over several entries** in the browser's history menu, onto a
  screen whose page differs from the one beneath only in its query, keeps the
  old query on that page. By reading, not run.
- **Two adaptive screens open in different navigators**: the address names the
  one that moved last. By reading, not run.

## Verification

Run on 2026-12-31 on a snapshot of 93802edc4 plus this review's changes. The
files changed here are the same in the commit this lands on.

| What | Result |
|---|---|
| runtime-vocabulary, runtime-shared, stack-navigator, swap-navigator, idea-ui-nav, backend-ssr, host-mock, mcp-catalog | 2709 passed, 8 failed |
| Those 8 again | passed. Seven are compile-fail tests that need `.cargo/config.toml` above the target directory, which the snapshot's lacked. `robot_calls_without_robot` needs a build without the `robot` feature |
| runtime-vocabulary with `robot` | 1215 passed, the same 7 failed for the same reason |
| mcp-design-server and the recipe check | 19 passed |
| stream-spike | 103 passed, T-43 among them. 1 failed, #4315 |
| Browser: backend-web, all of it | 391 passed, T-12, T-13, T-28, T-34, T-35 and T-41 among them |
| Browser: stack-navigator `hydration_web` | 4 passed, T-42 among them |
| Browser: the recipe, `settings_web` | 1 passed |
| The 11 new navigation tests on b57949a62's code | all fail. Each browser one was run alone |
| `cargo check` of stack-navigator for the iOS simulator and Android | clean |
| `cargo check --release` of backend-web for wasm | clean |
| `lint_project` on the recipes | clean |

Not run: anything on a device, simulator or emulator.

## Release levels

Everything here is unreleased. Versions are today's.

| Crate | Now | Level | Why |
|---|---|---|---|
| `runtime-vocabulary` | 19.1.0 | major | New required fields on `NavSyncRegistration` and the robot's `NavSnapshotData`. #4302 and #4340 need it too. Bundle codec 38 |
| `runtime-shared` | 12.0.0 | patch | The style cache fix. No API change |
| `backend-web` | 21.0.1 | minor | Addresses change form. It follows `runtime-vocabulary` |
| `mcp-design-server` | 7.0.0 | minor | The recipe and two skills |
| `mcp-catalog` | 5.1.1 | patch | Guide text. #4242 already asks for a minor |
| `stack-navigator` | 21.0.0 | none for WP-8 | Only tests changed. #4302 needs its major |

`remoteattr` and `stream-spike` aren't published. An app and the remote bundles
it loads must be rebuilt on the same release.

## Rework

- **WP-R1** (#4385), in the spec's section 8: the browser's Back from a cold
  link into Settings shows the list. The gap is older than WP-8 and is listed
  under Limits in the [4340 review](4340-default-detail.md). It doesn't hold the
  release: the app's own Back is right, and the browser's goes to the page.

## Spec changes needed

Done in 0.8.2.

- **BR-37**: what a link to a page alone does over an open adaptive screen.
- **API-17**: what the seam gained beyond the predicate, `inside` and
  `current_fragment`.
- **WP-R1** added.

The device session should add one step to T-32: a cold link with a fragment into
a tab whose stack mounts after its data (finding 5).
