# Review of the default detail (#4340), WP-7

Reviewed 2026-12-31 against
[spec 4302](../4302-adaptive-presentation.md) 0.8.0. Commit: 5a1043712.
WP-8 (#4347, fragment addresses) isn't built and isn't part of this review.

**Verdict: ready, apart from T-32.** No rework packages. The review found
three bugs in where Back and the address go, one lost query and one doubled
bar in the recipe. All are fixed here, each with a test that failed before.
T-32, the checks on an iPad and an Android tablet, waits for Nicho.

## Conformance

### Business rules

| ID | Verdict | Note |
|---|---|---|
| BR-25 | Met | One function, `with_default`, decides. T-21, T-22, T-27 |
| BR-26 | Met after fix | T-21 and T-28 see no URL-sync call and no history entry. Finding 1: the front path was wrong after a native Back on a phone |
| BR-27 | Met | T-25, and T-24 for the lock (D-26) |
| BR-28 | Met | T-24, T-28 |
| BR-29 | Met | T-23, `a_hidden_default_is_disposed_with_its_list`, `a_covered_default_follows_the_retention` |
| BR-30 | Met after fix | T-23, T-27. Finding 4: a query in the route's pattern was dropped |
| BR-31 | Met | T-21, and both halves of T-26 |
| BR-32 | Met | T-33 |
| BR-33 | Met after fixes | T-34 covers a list that is the stack's first screen. Finding 3 is every other list |
| BR-34 | Met after fix | T-35, both halves. Finding 2: together with BR-33 the address stayed on the default's path |

### Use cases

| ID | Verdict | Note |
|---|---|---|
| UC-10 | Met | T-21, T-25, T-28, and the recipe in a browser. Back on an Android tablet: T-32 |
| UC-11 | Met | T-22, and the recipe in a browser |
| UC-12 | Met | T-24, T-28, T-34 |
| UC-13 | Met | T-23, T-33, and the recipe in a browser. On an iPad: T-32 |
| UC-14 | Met, with a limit | T-27, T-35. In the browser, Back from a cold link into a stack inside another stack: see Limits |

### Data and API

| ID | Verdict | Note |
|---|---|---|
| DB-5 | Met | `StackEntry::default` and `took_list`. `entry_count` and `seeded_paths` leave the default out |
| DB-6 | Met | Codec 37, with its line. T-31 |
| API-11 | Met after fix | Finding 4. The three panics: T-30 |
| API-12 | Met after fix | Finding 1 |
| API-13 | Met | T-29 |
| API-14 | Met | Had no test with a default. Added: `the_robot_sees_the_default_but_not_as_an_entry`, with the `robot` feature |

### Tests

| ID | Verdict | Note |
|---|---|---|
| T-21 to T-25 | Met | `navigator_presentation.rs`. Each checks what its item asks |
| T-26 | Written here | `a_default_detail_is_not_rendered` (`ssr.rs`) and `a_default_detail_comes_in_beside_the_adopted_list` (`hydration_web.rs`) |
| T-27 | Met | `cold_links_on_a_wide_window_bring_the_list_and_the_default` |
| T-28 | Written here | `back_from_a_category_shows_the_default_then_closes_settings` |
| T-29 | Met | `an_inline_region_with_a_default_draws_no_close_button` |
| T-30 | Met | Three tests, one per panic |
| T-31 | Met | `a_remote_default_detail_behaves_like_the_native_one` |
| T-32 | Not run | Needs Nicho's go |
| T-33 | Met | `push_when_narrowed_turns_the_showing_default_into_an_entry` |
| T-34 | Unit met, browser written here | `back_leaves_settings_from_a_picked_category` |
| T-35 | Unit met, browser written here | `a_link_to_the_default_folds_to_the_lists_address` |

### Work package, decisions and section 6

| ID | Verdict | Note |
|---|---|---|
| WP-7 | Met | One file outside Owns: `crates/streaming/spike/remoteattr/src/lib.rs`, T-31's bundle, approved |
| D-20 | Met | Named on the builder, typed by the route's params |
| D-21 | Met | One stack, one surface, one history. No empty state |
| D-22 | Met | Widening opens it, T-23. A page load counts as one, T-26 |
| D-23 | Met | T-21, T-28 |
| D-24, D-25 | Met | Three independent options, all off unless set |
| D-26 | Met | Recorded, and tested by `a_locked_default_keeps_its_place_and_ignores_escape_and_back` and `a_locked_default_holds_the_modal_around_it` |
| Section 6 | Met | The guide, `primitives.md`, `deep-links.md`, `ssr.md`, both skills, the recipe and the changelog |

## Findings

All fixed here. The regression tests for 1 to 4 failed on 5a1043712. The
browser half of 3 was found by reading, and its test was only run fixed.

1. **High. Native Back on a phone left the wrong screen in front.**
   `navigator.rs`, `pop_inner`. A stack with a default, never shown wide: push
   a row's detail, then swipe back or press Android's Back. The native
   container pops outside the driver, so `front_path` kept the closed detail.
   The list counted as hidden, which turns its portals and keys off, and it
   marked the closed row as open. `pop_inner` now sets the front path and
   query. Test: `regression_a_native_back_on_a_phone_puts_the_list_in_front`.
2. **Medium. `back_leaves` with `fold_own_link` kept the default's address.**
   `present.rs`, the fold in `sync_default`. A category is picked, which takes
   the list's history entry, and the default's own link is followed. The fold
   sent URL sync a `Pop`, but no entry of the list was below. The address
   stayed on the default's path. It now replaces the entry with the list's
   URL. Test:
   `regression_a_fold_over_a_detail_that_took_the_lists_place_writes_the_lists_url`.
3. **Medium. `back_leaves` was wrong where the list isn't the stack's first
   screen.** `present.rs`, `back_depth`, `back_override`, `dismiss_from` and
   `history_step`. With Projects over Home and a project picked:
   - system Back left the whole stack instead of going to Home;
   - with the list in a modal of the same stack, Escape did nothing, and
     native Back passed the modal by;
   - browser Back went to Home's address and left the list on screen.

   Back now goes where it goes from the default: under the list. Tests:
   `regression_back_from_a_detail_in_the_lists_place_goes_under_the_list`,
   `regression_escape_from_a_detail_in_the_lists_place_closes_the_modal_of_the_list`
   and, in a browser,
   `regression_browser_back_over_a_detail_in_the_lists_place_leaves_the_list_too`.
   BR-33 didn't say where Back goes here. It does since 0.8.1.
4. **Low. A default lost the query in its route's pattern.** `present.rs`,
   `DefaultSpec`. A route `/x?tab=notes` as the default: its screen read no
   `tab`, and choosing its own row opened a second entry. Test:
   `regression_a_default_keeps_the_query_of_its_routes_pattern`.
5. **Low. The recipe drew two bars on a phone.** `settings_categories.rs`. A
   pushed category had its own bar under the app's "Settings" bar, each with a
   back arrow. The spec has no rule against it (UC-7 allows a nested bar), but
   the design skill asks for one visible title. The app's bar now makes way
   for the category's. The recipe is checked in a live browser window by the
   new `recipes-check/tests/settings_web.rs`, wide, resized and on a phone.

## Limits

Left as they are. None is new with WP-7, or needs a rule changed.

- **Back from a cold link into a nested stack.** Only the outermost stack adds
  history entries on a first visit. A cold `/settings/security`, where Settings
  is a stack inside the app's, has the list beneath it in the app, so the bar's
  arrow goes there. The browser's Back leaves the page. UC-5 has the same
  limit. By reading, not run. WP-8 covers how a cold link adds its entries.
- **Reloading a nested default with `fold_own_link`** can leave a second
  `/settings` in the browser history. By reading, not run.
- **A resize and a navigation in the same flush**, with `push_when_narrowed`,
  can tell URL sync in the wrong order. By reading, not run. It needs both
  within one frame.
- #4354, a locked inner screen that Escape still closes, is filed apart.

## Verification

Run once on 2026-12-31, on a snapshot of 9555e36be plus this review's changes,
because another session's edits kept `idea-ui-layout` in the shared tree from
compiling for the web.

| What | Result |
|---|---|
| runtime-vocabulary, stack-navigator, swap-navigator, host-mock, idea-ui-nav, backend-ssr, mcp-catalog, mcp-design-server, recipe check | 1503 passed, 1 failed |
| The one that failed, alone | passed. `robot_calls_without_robot` needs a build without the `robot` feature, which the other packages turn on in a combined run |
| runtime-vocabulary with `robot` | 1199 passed |
| stream-spike `remote_attr` | 40 passed, T-31 among them |
| Browser: backend-web | 375 passed, T-28 and the browser halves of T-34 and T-35 among them |
| Browser: stack-navigator `hydration_web` | 3 passed, T-26 among them |
| Browser: the recipe, `settings_web` | 1 passed. It fails on the old recipe, with two back arrows |
| `cargo check` of stack-navigator for the iOS simulator and Android | clean |
| `lint_project` on the recipe and `idea-ui-nav/src/present` | clean |

The browser tests change the width the app reads. The real window keeps its
size.

Not run: T-32, or anything else on a device, simulator or emulator. The rest of
stream-spike has one failure, `every_idea_ui_component_s_props_cross_from_a_bundle`.
It fails the same way on 881bd6064, before WP-7, and is on #4315.

## Release levels

Everything here is unreleased, and so is #4302, so one release carries both.
Versions are today's.

| Crate | Now | Level | Why |
|---|---|---|---|
| `runtime-vocabulary` | 19.1.0 | major | `StackNavigatorPrim` has a new public field. #4302 already needs a major: it also changed `StackNav`, `NativePushHandle`, `NavSyncRegistration` and `NavCaps`. Bundle codec 37 |
| `stack-navigator` | 21.0.0 | major | `StackContext` has a new public field, and `StackBuilder` a new required method. #4302 needs it too |
| `idea-ui-nav` | 32.1.0 | minor by itself | No API change in WP-7. #4302's `present` module is additive. It re-exposes `runtime-vocabulary` types, so it follows that major |
| `mcp-design-server` | 7.0.0 | minor | A new recipe and skill text |
| `mcp-catalog` | 5.1.1 | patch | Guide text. #4242 already asks for a minor |
| `backend-web` | 21.0.1 | none for WP-7 | Only tests changed |

`StackNav::front_path` and `Presented::keeps_open` break nobody further: since
#4302 both types have private fields, so only the framework builds them. The
changelog said otherwise and is corrected. `remoteattr` and `recipes-check`
aren't published. An app and the remote bundles it loads must be rebuilt on
the same release.

## Rework

None.

## Spec changes needed

- **BR-33**: where Back goes when the list isn't the stack's first screen. Done
  in 0.8.1, as a clarification: the rule already said "as from the default".
- **T-32** should add iOS's edge swipe on a phone in a stack with a default
  (finding 1). The unit test drives a fake container.
