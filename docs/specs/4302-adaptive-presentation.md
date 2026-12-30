# 4302 Adaptive presentation

| | |
|---|---|
| Status | Built and [reviewed](reviews/4302-adaptive-presentation.md). T-20 failed on 2026-12-30. Open: #4327 to #4331 |
| Version | 0.3.8 |
| Author | Adaptive presentation spec session (Opus), 2026-12-30 |
| LumiTask | [#4302](https://lumitask.app/lumi/idealyst/t/4302) |
| Design | Section 5, UI-1 to UI-3. [Mockups](https://claude.ai/artifact/JLoQ6YMFMCxPsohAfeh5Ak), private to Nicho |
| Estimate | About 8 h of agent time (WP-1 2.5, WP-2 1.5, WP-3 2, WP-4 2), builds and tests included, plus 1.5 h review. Device checks need Nicho's Mac and are extra. |

## 1 Summary

**Problem.** On a wide screen a table row opens its details in a modal, a
drawer or a region beside the table. On a phone the same row pushes a
screen. A stack navigator can only push, so apps keep an `is_wide()` flag,
a second copy of the detail and their own URL and Back handling.

**Who it's for.** App authors with a list and a detail, and the people who
use those apps on more than one screen size.

**Goals.**
- One route per detail. It has a URL, and deep links, reload and Back work
  the same at every width.
- A per-route option says how the detail is presented. The window's width
  picks the form; the platform doesn't.
- The author owns the look. The framework owns the mechanism.
- Ready-made Modal, Drawer (four edges) and inline region.
- Crossing the width with a detail open keeps the detail's state.

**Non-goals.**
- A split pane (iPad Mail): two panes that are always there, each with its
  own history. The model leaves room for it (D-6).
- A UIKit sheet or an Android bottom-sheet presenter (D-1).
- Presenting swap navigator routes. A tab can hold a stack that presents.
- Drag to dismiss in the ready-made presenters. `Presented::back` and
  `dismiss` are enough for an author to build it.
- Shared-element transitions between a row and its detail.

## 2 Feature description

A stack route gets a **presentation**. It is either *push*, as today, or
*over*: the screen beneath stays visible and the route's screen goes into
a surface the author supplies.

Words used below:

- **Presenter**: an author's function that draws a surface around the
  detail, as `.layout()` draws chrome around `{nav.outlet}`.
- **Surface**: one mounted presenter.
- **Base screen**: the nearest entry, from the top of the stack down, whose
  current form is push. The root is always a base.
- **Beneath**: visible, but with a surface over or beside it.
- **Front**: the top entry of the stack. The URL names it.
- **Wide** and **compact**: at or above the route's threshold, and below it.

The stack is the same list of entries at every width. Only the place each
screen is drawn changes. That is why Back, URLs and state don't depend on
the width.

**What the core guarantees and what a presenter decides**

| Core (stack navigator) | Presenter (library or app) |
|---|---|
| The detail is a route with a URL and query state | Whether there is a scrim, and its look |
| The base screen stays mounted, visible and unscrolled | Position, size, shape, elevation |
| Every dismissal is a pop, and Back works | Enter and exit animation, and how long the exit takes |
| Which form applies, and moving the live screen between forms | Whether pressing outside dismisses |
| Escape closes the surface unless something above it takes the key | Whether it is modal (blocks the screen beneath) |
| Focus returns to where it was when the surface closes | Trapping focus, and the dialog or region role |
| Title, buttons and the back lock, handed over as data | Drawing the header, or none |

**Prior art**

- UIKit adapts a presentation to the size class, and a split view collapses
  into one navigation stack. `showDetailViewController` is the model for
  `show` (API-4). Written from knowledge: Apple's pages didn't load when
  checked.
- Material's [list-detail layout](https://developer.android.com/develop/ui/compose/layouts/adaptive/canonical-layouts)
  shows one pane on compact and medium widths and both on expanded ones
  (840 dp and up).
- Next.js [intercepting routes](https://nextjs.org/docs/app/api-reference/file-conventions/intercepting-routes)
  open a route as a modal on a click, but as a full page on reload or from
  a shared link. We differ (D-3).
- React Navigation's native stack has a per-screen
  [`presentation`](https://reactnavigation.org/docs/native-stack-navigator).
  Its docs describe no change by screen size.

### 2.1 Business rules

**Form**

- **BR-1** Window width decides the form, through the app's breakpoint
  table. The default threshold is `Lg` (1024). A route MAY set another.
  The platform MUST NOT decide.
- **BR-2** Without a presentation a route behaves exactly as today. The
  root entry is always drawn as a base, whatever its route says.
- **BR-3** In push form, iOS and Android use the native presenter they use
  today.
- **BR-4** Consecutive entries above the base with the same presenter share
  one surface, which shows the last of them. A different presenter opens a
  new surface above.
- **BR-5** A push-form route pushed from a surface becomes the base. The
  surfaces under it unmount without an exit animation. Popping it brings
  them back.

**What stays mounted**

- **BR-6** The base screen and the shown entry of each surface MUST be
  mounted. This holds under `StackRetention::Rebuild`, the web default,
  which disposes only screens that stop being visible.
- **BR-7** Opening, changing or closing a surface MUST NOT move the base
  screen's scroll position, rebuild it or hide its own portals.
- **BR-8** Crossing the threshold MUST move the live screen, not rebuild
  it. Signals, field text and nested navigators survive. Focus and scroll
  survive where BR-19 and the backend's scroll keeping allow. Iframes and
  playing video MAY restart.
- **BR-9** A crossing isn't animated and changes neither the stack nor the
  URL.

**Dismissal**

- **BR-10** Every dismissal is a pop. The stack and the URL change at once.
  The leaving screen stays mounted in its surface, not front, until the
  presenter's `exit_ms` has passed.
- **BR-11** Browser Back, Android Back, the desktop back shortcut and swipe
  back pop one entry. Escape, a close button and an outside press close
  the whole surface.
- **BR-12** `back_enabled(false)` on the front screen blocks everything in
  BR-11 except browser Back, which a page can't block. It also blocks a
  route link or `show` that would replace that screen (D-18), and the
  bar's back arrow while that screen is presented (D-19). A programmatic
  `pop` still works.
- **BR-13** Escape goes to the topmost overlay. A menu open inside the
  detail closes first. An Escape a focused field used closes nothing.
- **BR-14** While a surface is open over a natively pushed base, system
  Back MUST close the surface and leave the base in place. If the user
  swipes the base itself away, every entry above it goes with it.

**Screens beneath**

- **BR-15** A screen beneath counts as shown: its portals stay, and
  `active_query()` returns its own query.
- **BR-16** `on_key` reaches the front screen. It also reaches a screen
  beneath when every surface above that screen is non-modal.
- **BR-17** A route link pressed in a screen beneath, to a route presented
  over it, replaces everything above that screen. So choosing row 2 with
  row 1 open leaves one entry, and Back closes it. A link inside the
  detail pushes. While the front screen locks Back, a press in the screen
  beneath that would replace it does nothing (BR-12).
- **BR-18** The navigator's own bar describes the base screen: title,
  buttons, back arrow, and what its back arrow does. The surface gets the
  shown entry's.

**Focus and accessibility**

- **BR-19** When a surface closes, keyboard focus returns to the element
  that had it before the surface opened, if that is still mounted and the
  user hasn't moved focus elsewhere. A crossing keeps focus in the detail.
- **BR-20** A modal presenter MUST trap focus and carry a dialog role named
  by the screen's title. A non-modal one MUST NOT trap or take focus. It
  carries a region role with that name.
- **BR-21** Every label a ready-made presenter adds, such as "Close", MUST
  be replaceable by the app.

**Links**

- **BR-22** Opening a presented route from outside (cold or warm link,
  reload) puts its parent beneath it at every width, so Back goes to the
  parent. The parent is the registered route matching the longest proper
  prefix of the path, or the configured initial if none does. Routes
  without a presentation keep today's stack.
- **BR-23** A reload MUST NOT add browser history entries.
- **BR-24** Server-rendered pages and the first client render use compact
  form. The client switches to wide in its first animation frame.

### 2.2 Use cases

- **UC-1 Row to modal, wide**
  - Actor: a person at a desktop browser.
  - Starts with: `/projects`, scrolled halfway.
  - Steps: click a row; read; press Escape.
  - Result: the modal opens and the URL is `/projects/42`. The table
    behind hasn't moved. Escape closes the modal, the URL is `/projects`,
    and focus is on the row.
  - Fails when: the id is unknown → the detail screen shows its not-found
    content in the modal.
- **UC-2 Row to screen, phone**
  - Actor: a person on a phone, in the app or in a browser.
  - Starts with: `/projects`.
  - Steps: tap a row; swipe back or press Back.
  - Result: a normal push and pop. On iOS and Android it is native.
  - Fails when: the detail locks Back → it stays.
- **UC-3 Inline region**
  - Actor: a person triaging on a laptop.
  - Starts with: `/inbox`, whose route uses the inline region at the
    trailing edge.
  - Steps: click row 1; click row 2; press browser Back.
  - Result: the list narrows and the detail sits beside it. Row 2 replaces
    row 1 without the region closing. The list keeps its scroll, and J/K
    still work in it. Back closes the region and the list widens.
- **UC-4 Rotate or resize**
  - Actor: a person with an iPad, or dragging a browser window.
  - Starts with: a detail open in a drawer with a half-typed comment.
  - Steps: rotate to portrait; go on typing; rotate back.
  - Result: the detail becomes a pushed screen, then a drawer again, with
    the comment intact. Back from the pushed form shows the list.
- **UC-5 Shared link**
  - Actor: a person opening `/projects/42` from a message.
  - Result: wide shows the detail over the list. Narrow shows the detail.
    Back shows `/projects` in both. Reloading changes nothing, and Back
    still needs one press.
  - Fails when: no route matches a parent path → the initial screen is
    beneath.
- **UC-6 Going deeper**
  - Actor: a person in a detail that links to another detail.
  - Steps: open 42; follow its link to 57; press Back; press Escape.
  - Result: 57 shows in the same surface with a back arrow. Back shows 42.
    Escape closes the surface.
- **UC-7 Detail with its own steps**
  - Actor: a person in a detail that holds a nested stack
    (`/projects/42/tasks/7`).
  - Result: the steps push inside the surface, and Back pops them first.
    The URL carries both. A crossing keeps the nested stack.
- **UC-8 Unsaved changes**
  - Actor: a person editing in a modal whose screen set
    `back_enabled(false)`.
  - Steps: press Escape, press outside, press Android Back.
  - Result: nothing closes. The app's own Discard button pops.
- **UC-9 Author's own surface**
  - Actor: an app author.
  - Steps: write a presenter that draws a panel from the top with no scrim.
  - Result: Back, Escape, URL, state and crossing work with no code beyond
    the panel.

## 3 Data model

No database.

- **DB-1 `StackEntry`** (`handlers/navigator.rs`) stays the logical record.
  Its form isn't stored: it is worked out from the route's presentation and
  the current breakpoint (BR-1).
- **DB-2 Surface record** (new, private to the stack handler): presenter,
  the live surface, its outlet node once mounted, its `open` signal, the
  focus saved when it opened, and any leaving screen with its timer.
- **DB-3 Browser history tag** (`history.state.__idealyst_nav`): no new
  field. The existing "entry below" id tells a reload from a first visit
  (BR-23).
- **DB-4 Remote codec**: `Node::StackNavigator` gains the presentations and
  the exported stack context gains the slot. `CODEC_VERSION` goes up by
  one, with a line in its list.

## 4 API

### 4.1 Existing code

| Code | Use | Change |
|---|---|---|
| `vocabulary/src/handlers/navigator.rs` `StackShared`, `mount_stack_navigator` | the stack | Extended (API-6) |
| `vocabulary/src/prims/portal.rs` `ScreenNav` | who is shown | Extended (API-5) |
| `vocabulary/src/key_input.rs` `on_key` | screen shortcuts | Extended (BR-16) |
| `vocabulary/src/escape_dismiss.rs` | overlay order for Escape | Extended (API-7) |
| `runtime_shared::system_back::add_navigator_handler` | Back without a native presenter | Reused as is. With one, see API-8 |
| `current_breakpoint()` | fires only when the bucket changes | Reused as is |
| `native_push::NativePushHandle` | iOS and Android push | Extended (API-8) |
| `backend/web/src/newcore_url_sync.rs` | history | Extended (API-9) |
| `idea_ui::Modal` | portal, focus trap, exit | Reused by the modal presenter. Extended: mounts at rest (D-13), `on_back` (D-14), live name (D-17) |
| `vocabulary/src/prims/portal.rs` `PortalPrim` | dismissal | Extended: `on_back` (D-14) |
| `idea_ui_nav::StackHeader` | the bar | Reused as is, in the layout. The ready-made presenters draw their own row (D-16) |
| `idea_ui_nav::Drawer` | in-layout sidebar, two sides, no focus trap | Not used. Stays as it is |
| `idea_ui_layout::SplitView` | two fixed regions | Not used (D-6) |

### 4.2 New and changed

- **API-1 `Presentation` and `Presenter`** (`vocabulary/src/prims/`,
  re-exported by `stack-navigator`)

  ```rust
  Presentation::push()                    // the default
  Presentation::over(presenter)           // at every width
  Presentation::adaptive(presenter)       // wide: presenter; compact: push
      .compact(other_presenter)           // compact: a sheet, say
      .wide_from(Breakpoint::Md)          // default Lg

  Presenter::new(|p: Presented| -> Element { .. })
      .modal(false)                       // default true
      .exit_ms(240)                       // default 0
  ```

  - `Presenter` is a cheap clone and equal by identity, which is what BR-4
    compares.
  - Serves: UC-1 to UC-4, UC-9.

- **API-2 `Presented`**, what a presenter receives. Also available through
  `inject::<Presented>()` inside the surface.

  | Member | Meaning |
  |---|---|
  | `outlet() -> Element` | where the screen goes. Exactly one mounted at a time. MAY be called again after the last one unmounted (`Modal` rebuilds its content per open) |
  | `open: ReadSignal<bool>` | false from the pop until the surface unmounts |
  | `dismiss: Rc<dyn Fn()>` | close the surface (BR-11). Does nothing when locked |
  | `back: Rc<dyn Fn()>` | pop one entry. Does nothing when locked |
  | `can_dismiss: ReadSignal<bool>` | false while the front screen locks Back |
  | `depth: ReadSignal<usize>` | entries in this surface. Show a back arrow above 1 |
  | `header() -> StackHeaderState` | tracked: the shown entry's title and buttons |
  | `enter: bool` | true when a push opened this surface. False after a crossing, a cold link, a reload or the first client frame: the surface then mounts at rest (BR-9, D-13) |

  - The outlet fills a bounded parent and scrolls vertically by itself
    when the navigator's main outlet is scroll content. Those screens grow
    with their content and would overflow the surface otherwise.
  - Errors: a presenter that mounts no outlet logs a warning naming the
    route. Two outlets at once panic in debug builds.
  - Serves: UC-1, UC-3, UC-6, UC-8, UC-9.

- **API-3 Stack builder**
  - `StackBuilder::present(route, Presentation)`, and the same on the
    vocabulary's `StackNavigatorBuilder`. An unregistered route panics in
    debug builds.
  - `StackContext::presented: Element`, the slot where surfaces mount.
    An inline region needs it in the layout:

    ```rust
    .layout(|nav| ui! {
        view(style = Row) { { nav.outlet } { nav.presented } }
    })
    ```

    It adds no box of its own, so a presenter's root is a direct child of
    the author's container. A layout that leaves it out gets surfaces
    after the layout. That suits anything drawn in a portal.
  - `StackNavigatorPrim` gains `presentations` and `screen_header`, a
    reader for the SDK's options beside `screen_behavior`.
  - Serves: UC-1, UC-3.

- **API-4 `NavHandle::show` and `show_with_state`**, also on `StackHandle`
  - Opens a route over the base screen, replacing whatever is presented
    there. With nothing presented it is a push. It does nothing while the
    screen it would replace locks Back (D-18).
  - It expands at dispatch into the pops and one replace, or a push, so
    `NavCommand` doesn't change.
  - Route links do this by themselves (BR-17). `show` is for rows with an
    `on_click`.
  - Serves: UC-3.

- **API-5 `ScreenNav`**
  - `is_shown()` is true for the front screen and for screens beneath.
  - `is_front()` and `is_front_untracked()` are new.
  - `active_query()` returns this screen's own query while shown.
  - Serves: UC-3, BR-15, BR-16.

- **API-6 `StackNav` and `StackContext`**
  - `active_route`, `active_path`, `query` and `depth` keep describing the
    front entry and the whole stack.
  - `screen_chrome`, `can_go_back` and `pop` describe the base screen
    (BR-18). `pop` there removes the base and everything above it, and
    does nothing while a presented front screen locks Back (D-19). With
    nothing presented this is what they do today, so existing layouts
    need no change.
  - `NavHandle::pop` pops the front entry, as today.
  - The Robot's snapshot adds `visible`, the paths on show, base first.
    Its pop checks `depth`, not `can_go_back`.
  - Serves: UC-1, UC-6.

- **API-7 Escape and focus**
  - A surface registers with `escape_dismiss`. One app key listener closes
    it when it is the topmost live entry, so an inline region with no
    portal hears Escape too.
  - `PortalOps`-style capability, new, defaulting to nothing:
    `save_focus(&self) -> Option<Box<dyn Any>>` and
    `restore_focus(&self, saved) -> bool`. Implemented by web, iOS
    (including VoiceOver), Android and macOS.
  - A portal takes an optional `on_back`, for system Back alone. Unset, Back
    calls `on_dismiss` as today. Escape always calls `on_dismiss`. Only
    Android sends Back to a portal. The ready-made presenters pass
    `Presented::back` (D-14).
  - Serves: UC-1, UC-6, BR-11, BR-13, BR-19.

- **API-8 `NativePushHandle`**, two new fields
  - `restack: Rc<dyn Fn(Vec<Rc<dyn Any>>)>`: show exactly these screens,
    unanimated. Used for a crossing and for a base change with several
    entries.
  - `set_back_override: Rc<dyn Fn(Option<Rc<dyn Fn()>>)>`: while set,
    system Back calls it and pops nothing natively. Set while a surface is
    open. iOS ignores it, since its swipe acts on the base (BR-14).
  - The struct is built literally by the iOS and Android helpers and by one
    test, so all three change together.
  - Serves: UC-2, UC-4, BR-14.

- **API-9 URL sync**
  - `NavSyncRegistration` carries every seeded entry's path, not only the
    initial one.
  - A first visit writes one history entry per seeded entry. A reload,
    recognised by the tag, writes none (BR-23).
  - Serves: UC-5.

- **API-10 Ready-made presenters** (`idea_ui_nav::present`)

  ```rust
  present::modal(ModalOptions::default())    // size, ModalPresentation, labels
  present::sheet()                           // Modal as a bottom sheet
  present::full_screen()                     // Modal, full screen
  present::drawer(Edge::Trailing)            // Leading, Trailing, Top, Bottom
  present::inline(Edge::Trailing)            // reflow, non-modal
  ```

  - Each has an options form: size, outside press on or off, scrim on or
    off, header on or off, label overrides, slot styles.
  - Leading is the left edge and Trailing the right, like `DrawerSide`.
    The framework has no reading direction yet; one helper maps the
    edges, so right-to-left support later changes one place.
  - `Edge` is new. `DrawerSide` keeps its two values.
  - Serves: UC-1 to UC-4.

**Per backend**

| Backend | Compact push | Surfaces | Focus and Escape |
|---|---|---|---|
| Web | outlet swap | yes | trap, restore, Escape |
| iOS, iPadOS | `UINavigationController` | yes, beside or over it | VoiceOver confinement, restore, hardware Escape |
| Android | `RustStackPresenter` | yes; Back closes the surface first | trap, restore |
| macOS | outlet swap | yes | Escape, restore. Its portals have no focus trap today |
| Linux | outlet swap | yes | Escape. Focus is taken but not confined; no restore |
| Windows, GPU, CPU | outlet swap | yes | Escape where keys arrive. No trap or restore |
| SSR | compact only (BR-24) | none | none |
| Terminal, Roku, email | as today | not verified, and not in this change | none |

The missing traps are existing portal gaps that every `Modal` shares. They
aren't fixed here.

## 5 Design

Mockups: [Adaptive presentation mockups][mock], private to Nicho until he
shares them. The first frame works: open rows, change the edge, lock Back.
Where a frame and this text differ, this text wins.

[mock]: https://claude.ai/artifact/JLoQ6YMFMCxPsohAfeh5Ak

**These are defaults (D-5).** The core draws nothing. A route can use a
presenter below as it is, change its options, or pass its own
`Presenter::new`. Nothing here is a rule for an author's own presenter.

Parts marked (D-n) rest on that decision in section 9.

**What an author can change**

| Option | Modal | Sheet | Full screen | Drawer | Inline |
|---|---|---|---|---|---|
| Size | `width` 640, `max_height` 720 | the `surface` slot's `max_width`, 560 | none, it fills | `size`: 480 wide or 420 tall | `size`: 400 wide or 320 tall |
| Place | `presentation`: `Centered` (default) or `Top` | bottom | fills | `Edge` | `Edge` |
| `scrim`, on | yes | yes | has none | yes | has none |
| `outside_press`, on | yes | yes | nothing outside | yes | has none |
| `header`, on | yes | yes | yes | yes | yes |
| `close_label`, `back_label` | yes | yes | yes | yes | yes |
| `styles`, by slot | `surface`, `header`, `backdrop` | same | `surface`, `header` | `surface`, `header`, `backdrop` | `surface`, `header` |

Sizes are logical px. An option a presenter lacks is left out of its options
type, not ignored. Colours, radii and spacing are theme tokens, so an app's
theme restyles all five, in light and dark, with no option set.

**The header row**, the same in all five (D-16)

- Order: back arrow, the screen's `header_left`, title, the screen's
  `header_right`, close. The title takes the free width.
- Back arrow: only while `depth` is above 1. Close: always.
- Back and close are `IconButton`, `variant::Ghost`, `IconButtonSize::Md`
  (32 px), with lucide `ARROW_LEFT` and `X`.
- Title: `Typography`, `typography_kind::H3`, one line, ending in an
  ellipsis when it doesn't fit.
- The screen's buttons: `Button`, `variant::Ghost`, small, showing the
  label, or the icon's name when there is no label, as `StackHeader` does.
- At least 56 px tall. Padding `spacing.md` above and below, `spacing.lg` at
  the sides, gap `spacing.sm`. Background `color.surface`, with a 1 px
  `color.border` line under it.
- It sits above the outlet and never scrolls. It is part of the surface's
  content, not `Modal`'s `header` section, because it can come and go
  between entries while the surface is open.
- With `hide_header(true)` on the shown screen, or `header` off, there is no
  row and no line, and the outlet starts at the surface's top edge. The
  screen then draws its own way out with `inject::<Presented>()`. The docs
  say so, since iOS has no Escape key and a full screen has no outside.

The outlet takes all the height that is left. A presenter adds no padding
around it: the screen brings its own gutters, as it does when pushed.

**States every presenter shares**

| State | What it shows |
|---|---|
| One entry | Title and close |
| Several entries | Back arrow, title and close. Title and buttons change with the entry. No transition between entries |
| Back locked | Back and close keep their place, disabled (dimmed). Outside presses, Escape and Android Back do nothing. The screen's own buttons still work |
| Header hidden | No row. The screen fills the surface |
| Long content | The outlet scrolls under the fixed header. The surface doesn't grow |
| Short or empty content | The surface keeps its size, with `color.surface` below the content |
| Loading | The surface opens at full size at once with the route's title. The screen draws its own skeleton or spinner |
| Error, not found, no permission | The screen's own message, inside the surface. Header and close still work |
| No title | The space stays blank and close stays at the end. The dialog or region has no name |
| Closing | The last content stays while the exit plays and takes no presses |
| Mounted by a crossing or a link | At rest in its first frame, with no enter (D-13) |

**Actions every presenter shares**

| Control | Calls | Then |
|---|---|---|
| Close | `Presented::dismiss` | The surface closes, the URL is the base's, focus returns (BR-19) |
| Back arrow | `Presented::back` | The entry before it shows |
| Escape | `Presented::dismiss` | As close, once menus inside have closed (BR-13) |
| Outside press, modal and drawer | `Presented::dismiss` | As close. With `outside_press` off it does nothing |
| Android Back | `Presented::back` (D-14) | One entry pops. The last one closes the surface |

None of these can fail. While Back is locked they do nothing. `Modal` is
therefore always given `dismissable = true` and the lock is left to
`Presented`: `Modal` reads `dismissable` once per open, and a screen can lock
Back later.

**Copy.** Both strings are accessible names; neither is drawn. An app
replaces them for all presenters (D-15) or per presenter.

| Where | Text |
|---|---|
| Close button | `Close` |
| Back arrow | `Back` |

Titles, empty states and errors are the app's. The recipe's not-found screen
says "Project not found" and "It may have been deleted, or the link is
wrong."

**Flows**

| Use case | Item | What the person sees |
|---|---|---|
| UC-1 | UI-1 | The scrim fades in and the card settles over a table that hasn't moved. Escape: both fade, and the row has focus |
| UC-2 | UI-1 | A pushed screen under the app's own bar. No presenter is drawn |
| UC-3 | UI-3 | The list narrows and the region is there. Another row swaps its content in place. Back: the list widens |
| UC-4 | UI-2 | On rotation the drawer is gone and the same screen fills the window, then the other way round. No animation |
| UC-5 | UI-1, UI-2, UI-3 | Wide: list and surface are both there in the first presented frame, at rest |
| UC-6 | UI-1, UI-2, UI-3 | The content changes in place and a back arrow appears |
| UC-7 | UI-1, UI-2, UI-3 | The nested stack draws its own bar, if it has one, inside the outlet. The surface's arrow counts only its own entries |
| UC-8 | UI-1, UI-2, UI-3 | Dimmed back and close, and the screen's Discard |
| UC-9 | none of these | The author's own panel, with `StackHeader` or a header of their own |

- **UI-1 Modal, sheet and full-screen presenters**
  - Serves: UC-1, UC-2, UC-5 to UC-8.
  - Layout: `Modal` with `scrolls = false` and `fill = true`. Its content is
    the header row, then the outlet, with the `body` slot's padding and gap
    at zero. `Modal`'s `header` and `footer` stay unset.
    - `present::modal`: a centered card, 640 wide and 720 tall, less when
      the window is smaller (`Modal` keeps 16 px on every side).
    - `present::sheet`: `ModalPresentation::Sheet`, 78% of the safe height,
      full width up to 560, centered. No grabber, since it can't be dragged.
    - `present::full_screen`: `ModalPresentation::FullScreen`.
  - Look: `Modal`'s own slots, unchanged. Scrim off makes the `backdrop`
    slot's background transparent. The page is still blocked and an outside
    press still closes.
  - Actions: as shared. Outside press off is an `on_backdrop_press` that
    does nothing, so Escape still closes.
  - States: as shared.
  - Motion: `Modal`'s. A card and a full screen take 180 ms in and 150 ms
    out; a sheet takes 180 ms in and 240 ms out.
  - Accessibility: `Role::Dialog`, focus trapped, named by the shown
    screen's title. The name changes when the entry does (D-17).
  - Responsive: `adaptive(present::modal(..))` is a modal from `Lg` and a
    push below it. `.compact(present::sheet())` gives a sheet there. Safe
    areas and the keyboard are `Modal`'s.
  - Link: [UI-1 frames][mock], sections "UI-1".

- **UI-2 Drawer presenter, four edges**
  - Serves: UC-4 to UC-8.
  - Layout: one full-window portal holding the scrim and the panel. The
    panel is the header row, then the outlet.
    - Leading and trailing: full height, 480 wide, always leaving 56 px of
      page to press.
    - Top and bottom: full width, 420 tall, at most 78% of the safe height
      (`SHEET_MAX_HEIGHT_FRACTION`).
  - Look: `color.surface`. The two corners facing the page have
    `radius.lg`; the ones on the window's edge are square. A 1 px
    `color.border` line on the side facing the page. Shadow
    `effect.shadow`, 4 px down, 16 px blur. Scrim `color.overlay`, which is
    darker in the dark theme.
  - Actions: as shared.
  - States: as shared, for each edge. With scrim off only the tint goes. The
    page is still blocked and an outside press still closes. A page that
    must stay usable wants UI-3, or the author's own `.modal(false)`
    presenter.
  - Motion: the panel slides its full size in from its edge and back out,
    240 ms, `EaseOut` both ways, while the scrim fades. `exit_ms` is 240.
    With `reduce_motion()` it fades in place for the same 240 ms.
  - Accessibility: as UI-1: `Role::Dialog`, trapped, named by the title.
  - Safe areas: the panel pads for the insets on the edges it touches, so
    its background runs under the status bar and home indicator and its
    content doesn't.
  - Keyboard: a leading, trailing or top drawer ends its content at the
    keyboard. A bottom drawer lifts onto it and gets shorter if it must.
  - Responsive: same sizes on tablet and desktop. The default threshold
    makes it a push on phones and on a tablet held upright. With
    `over(..)` on a phone the 56 px and 78% limits still hold.
  - Link: [UI-2 frames][mock], sections "UI-2".

- **UI-3 Inline region, four edges**
  - Serves: UC-3, UC-5 to UC-8.
  - Layout: a plain `view` in `nav.presented`: the header row, then the
    outlet. No portal, no scrim, no shadow, square corners.
    - Leading and trailing: 400 wide, the layout's full height.
    - Top and bottom: 320 tall, the layout's full width.
    - Never more than half the container, so the list keeps the other half.
    - It neither grows nor shrinks. The list takes what is left.
  - The author's layout places it. `Edge` decides the axis and which side
    has the divider:

    | `Edge` | Container | Order |
    |---|---|---|
    | Trailing | `Row` | outlet, then presented |
    | Leading | `Row` | presented, then outlet |
    | Bottom | `Column` | outlet, then presented |
    | Top | `Column` | presented, then outlet |

  - Look: `color.surface` and one 1 px `color.border` line on the side
    facing the list. The divider can't be dragged.
  - Actions: as shared, with no outside press. Pressing another row replaces
    the detail (BR-17).
  - States:
    - Closed: nothing is drawn, not even the divider, and the list has the
      whole container.
    - Open: as shared. The list stays live: it scrolls, takes keys and keeps
      focus.
    - Replaced by another row: the region stays put. Header and content
      change at once.
    - Several entries, Back locked and the rest: as shared. A locked detail
      leaves the list usable, but pressing a row that would replace it does
      nothing (D-18).
    - The selected row is the app's. The recipe highlights it with
      `ListItem`'s `active`.
  - Motion: none, in or out (`exit_ms` 0). The list would lay out again on
    every frame, and `SplitView` snaps too.
  - Accessibility: `Role::Region` named by the title. Focus stays on the row
    that was pressed. The region follows the reading order of the layout.
  - Safe areas: none of its own, like `StackHeader`. The container carries
    `safe_area`, since only the author knows whether a bar sits above it.
  - Responsive: `adaptive` makes it a push below `Lg`. The docs advise
    against `over(present::inline(..))`, which would halve a phone.
  - Link: [UI-3 frames][mock], sections "UI-3".

## 6 Cross-cutting

- Permissions: None.
- Security and privacy: route params from a URL stay untrusted input, as
  today. A screen's own query stays its own (BR-15), so a detail's state
  doesn't leak into the list.
- Performance: a stack with no presentation creates no surface, breakpoint
  subscription or key listener. An open surface keeps one more screen
  mounted on web. A crossing costs one move per visible screen.
- Offline and sync: None.
- Logging: warnings for a presenter with no outlet. Nothing else.
- Rollout and flags: no flag. It is opt-in per route. Added public fields
  on `StackNav`, `StackContext`, `StackNavigatorPrim`, `NativePushHandle`
  and `NavSyncRegistration` can break code that builds those structs
  itself. The release manager picks the level.
- Existing data and users: two changes reach apps that present nothing. A
  reload of a pushed screen stops adding a history entry (BR-23), and
  `active_query` handling after a pop is corrected (WP-2). Both go in the
  changelog.
- Docs: `crates/mcp/catalog/guides/navigation.md`, `docs/primitives.md`
  (Navigation), `docs/deep-links.md`, `docs/ssr.md`,
  `docs/accessibility.md`, the design server's `navigation.md` and
  `adaptive.md` skills, and a new `list_detail.rs` recipe. They present
  list-detail as the main pattern, under the name "adaptive presentation".
  The `list_detail_adaptive.rs` recipe stays for a pane that is always
  there, and points to the new one.

## 7 Test plan

Tests on the recording host live in a new
`crates/runtime/vocabulary/tests/navigator_presentation.rs` unless noted.

- **T-1** Wide: pushing a presented route mounts the surface, and the list
  is neither rebuilt nor detached, under both retentions. Proves: UC-1,
  BR-4, BR-6, BR-7. Level: unit. Passes when: the list's build count is 1
  and its node never left the outlet.
- **T-2** Compact: the same app gives the same host operations as a plain
  stack. Proves: UC-2, BR-2, BR-3. Level: unit. Passes when: the recorded
  operations are equal.
- **T-3** Crossing `Lg` both ways keeps the node, a signal's value and a
  nested stack. The stack and URL commands are untouched. Proves: UC-4,
  UC-7, BR-1, BR-8, BR-9. Level: unit. Passes when: build count stays 1 and
  no URL-sync call is made.
- **T-4** `dismiss` on a two-entry surface pops both, `back` pops one, and
  a lock stops both, and a list link and `show`, but not
  `NavHandle::pop`. Proves: UC-6, UC-8, BR-11, BR-12. Level: unit. Passes
  when: depths match and `can_dismiss` is false while locked.
- **T-5** With `exit_ms(200)` the screen's cleanup runs after the timer,
  `open` is false at once, and pushing again meanwhile reuses the surface.
  Proves: BR-10. Level: unit. Passes when: cleanup order matches.
- **T-6** Beneath: portals stay visible, `active_query` is its own,
  `on_key` fires under a non-modal surface and not under a modal one.
  Proves: BR-15, BR-16. Level: unit, in `navigator_kept_screens.rs`.
  Passes when: counts match and no portal is hidden in between.
- **T-7** A link in the list replaces the open detail and a link in the
  detail pushes. `show` matches the first, also from two entries deep.
  Proves: UC-3, UC-6, BR-17. Level: unit. Passes when: depths are 2 and 3,
  and Back lands on the list and the first detail.
- **T-8** The layout's title, back arrow and `pop` follow the base while a
  detail is presented. Proves: BR-18. Level: unit, in the stack SDK's
  tests. Passes when: `header_state` gives the list's title.
- **T-9** Escape closes a menu inside an inline region first, then the
  region. An Escape a field used closes neither. Proves: BR-13. Level:
  unit, plus a browser test, since web dispatches the two listeners
  separately. Passes when: one press closes one thing.
- **T-10** A push-form route from a surface hides it, and popping restores
  the surface with the same screen under `Retain`. Proves: BR-5. Level:
  unit. Passes when: the surface count goes 1, 0, 1.
- **T-11** A cold link to `/projects/42` seats initial, `/projects`, 42. A
  warm one does the same on top of the current stack, without a second
  `/projects`. A route with no presentation seats as today. Proves: UC-5,
  BR-22. Level: unit, in `inbound_links.rs`. Passes when: stack paths
  match.
- **T-12** Browser: a first visit adds the seeded entries. Three reloads
  leave `history.length` unchanged, and Back lands on `/projects`. Proves:
  UC-5, BR-23. Level: integration (`scripts/wasm-test-headless.sh`).
  Passes when: length and URL match.
- **T-13** Browser: `show` from two entries deep leaves the address bar and
  the next Back correct. Proves: BR-17. Level: integration. Passes when:
  the URL is the new detail's, then `/projects`.
- **T-14** The server renders the detail as a page, hydration adopts it
  with no mismatch, and the surface appears in the first frame with the
  same node. Proves: BR-24. Level: integration, in the stack SDK's
  `ssr.rs` and `hydration_web.rs`. Passes when: build count stays 1.
- **T-15** Browser: focus returns to the row on close, and a field in the
  detail keeps its focus and selection across a crossing. Proves: UC-1,
  UC-4, BR-19. Level: integration. Passes when: `activeElement` matches.
- **T-16** iOS and Android helpers: `restack` shows the given screens
  without animating or reporting a user pop. A native pop of the base with
  a surface open removes both entries. Proves: UC-4, BR-14. Level: unit
  where the helpers can be tested off-device, else device. Passes when:
  native and logical depths are equal.
- **T-17** Each ready-made presenter mounts, dismisses by its own controls,
  carries its role and name, and shows an app's label in place of "Close".
  Proves: BR-20, BR-21, UC-9. Level: unit, in `idea-ui-nav/tests`. Passes
  when: the accessibility tree matches.
- **T-18** Inline region at each edge: the list's box shrinks by the
  region's size and grows back. Proves: UC-3, BR-7. Level: unit (layout).
  Passes when: sizes match and the list's scroll offset is unchanged.
- **T-19** A remote bundle's presented route opens, dismisses and crosses.
  Proves: DB-4. Level: unit (`remote-loopback`). Passes when: it matches
  T-1 and T-4.
- **T-20** By hand, on Nicho's go: iPad rotation with text in a field and
  a nested stack, VoiceOver confinement, Android Back over an inline
  region, swipe back on the list beside one. Proves: UC-2, UC-4, UC-7,
  BR-14, BR-20. Level: e2e. Passes when: each matches its rule.

Unit-test suggestions:
- Base and surface grouping as a pure function over (form, presenter)
  lists: root presented, alternating presenters, push in the middle.
- Parent lookup: `/a/b/c` with only `/a` registered, a parameter parent, a
  trailing slash, a nested base.

## 8 Work breakdown

Worker: one session runs WP-1 alone first. WP-2 and WP-3 can then run at
the same time. WP-4 is last.

Model: Opus for WP-1, since moving live screens between outlets touches
teardown order, context and focus at once. Sonnet for the others.

The hours are agent sessions with their builds and tests. The total can't
be much smaller: WP-1 is one mechanism that isn't usable in halves, and
leaving out WP-2 or WP-3 would break reload on web or Back on Android.

- **WP-1 Core mechanism** (2.5 h)
  - Implements: DB-1, DB-2, API-1 to API-7 (not the backends' focus
    methods), API-8's fields, BR-1 to BR-13, BR-15 to BR-18
  - Owns: `crates/runtime/vocabulary/src/handlers/navigator.rs`, new
    `src/handlers/navigator/present.rs`, `src/prims/{navigator,portal}.rs`,
    `src/builders/navigator.rs`, `src/key_input.rs`,
    `src/escape_dismiss.rs`, `src/caps/`, `src/robot.rs`,
    `crates/sdk/client/navigators/stack/src/lib.rs`, `crates/dev/host-mock`,
    their tests, `docs/primitives.md`. Also, approved by the manager while
    building: compile-only edits to `src/remote/{host,bundle}.rs`, the iOS
    and Android helpers' `presenter.rs` and `tests/walker_ports.rs`;
    `src/handlers/portal.rs`, `src/builders/portal.rs`, `src/glue.rs` and
    `src/prims/mod.rs` for `on_back` and re-exports; one line in
    `src/callback_guard.rs`
  - Depends on: none
  - Done when: builds, fast checks pass, T-1 to T-8 and T-10 pass, and T-9's
    unit half passes
  - Notes:
    - Add API-8's two fields here, with do-nothing stubs in the iOS and
      Android helpers so they still compile. WP-3 fills them in.
    - Add `Presented::enter` (D-13) and the portal's `on_back`, falling back
      to `on_dismiss` (D-14).
    - A lock also stops a link or `show` that would replace the locked
      screen (D-18).
    - Keep one function that takes entries, forms and presenters and
      returns the base and surfaces. Everything else compares the last
      result with the next one.
    - Order for a move: detach the node, insert it in its new outlet, then
      drop the old surface. Never call `release_subtree` on a moved node.
    - Screens build in the main outlet's context frame even when first
      shown in a surface. That keeps a later move valid.
    - A surface's outlet may mount a flush after the screen is built, and
      again after `Modal` rebuilds its content. Insert when it mounts.
    - Write the beneath list where `mirror_command` writes `active_path`.
      Later, the list's portals would hide and show again and lose focus.
    - `screen_chrome` follows the base now, but the back lock and
      full-screen effect needs the front screen's options. Split them.
    - Escape: on web the portal's listener may close a menu and flush
      before the app key listener runs, which would then close the region
      as well. Mark a dismissal and clear the mark in a timer task. A
      microtask runs too early.
    - Give each screen its own `LinkActivator` that knows its entry (BR-17).
    - On web, evaluate the breakpoint first in an animation frame. The
      server drops frames, which gives BR-24. Its assumed width is 1280,
      so evaluating at mount would present there.
- **WP-2 URLs, links, server rendering and remote** (1.5 h)
  - Implements: DB-3, DB-4, API-9, BR-22 to BR-24
  - Owns: `crates/backend/web/src/newcore_url_sync.rs`, the seeding and
    inbound parts of `handlers/navigator.rs`,
    `crates/runtime/vocabulary/src/remote/`, stack SDK `tests/ssr.rs` and
    `tests/hydration_web.rs`, `docs/deep-links.md`, `docs/ssr.md`
  - Depends on: WP-1
  - Done when: builds, fast checks pass, T-11 and T-19 pass
  - Notes:
    - Reload: from reading the code, `register` replaces and pushes on
      every launch of a pushed screen, reloads included. Prove it with a
      failing test before the fix.
    - `show` from two entries deep stages a pop and a replace together. The
      replace records the new URL at dispatch, then the pop's
      `after_commit` writes the old one over it. `after_commit` also never
      restores `active_query`. T-13 covers both.
    - After a reload, Back may land on an entry the seeded stack didn't
      expect. The reconciler already follows the browser there. Keep that.
    - #3956 may also raise `CODEC_VERSION`. Take the next free number.
- **WP-3 Backends: native stacks, Back and focus** (2 h)
  - Implements: API-7 (the backends' focus methods), API-8, BR-14, BR-19
  - Owns: `crates/sdk/client/navigators/helpers/{ios,android}/`,
    `RustStackPresenter.kt`, `RustModalOverlay.kt` and its Rust side, focus
    methods in `crates/backend/web`,
    `crates/backend/ios`, `crates/backend/android` and
    `crates/backend/macos`, `crates/runtime/vocabulary/tests/walker_ports.rs`,
    `docs/accessibility.md`
  - Depends on: WP-1
  - Done when: builds for web, iOS, Android and macOS, fast checks pass, the
    off-device half of T-16 passes
  - Notes:
    - iOS: `Container::show(false)` already hands UIKit a whole stack.
      Reuse it.
    - Android: `RustStackPresenter` registers its Back callback after the
      app's (`RustSystemBack`), so it runs first and would pop the list
      under an open surface. Have it call the override instead. Turning the
      callback off isn't enough: an enclosing stack's callback would take
      the press. The override also needs it on when the native stack holds
      only the root.
    - A portal that traps focus takes Back in `RustModalOverlay`, before any
      `OnBackPressedDispatcher` callback, so the override never hears it.
      Send `KEYCODE_BACK` to the portal's `on_back` and leave
      `KEYCODE_ESCAPE` on `on_dismiss` (D-14).
    - `pop_logical` pops the top today. It must pop the base and everything
      above it.
    - A nested `UINavigationController` moves with its detail. Check its
      parent controller after the move (T-20).
- **WP-4 Presenters, recipe and guides** (2 h)
  - Implements: API-10, BR-20, BR-21, UI-1 to UI-3
  - Owns: new `crates/ui/idea-ui-nav/src/present/`,
    `crates/ui/idea-ui-nav/{Cargo.toml,src/lib.rs}`,
    `crates/ui/idea-ui/src/components/modal.rs`,
    `crates/ui/idea-ui/src/labels.rs`,
    `crates/ui/idea-ui-nav/tests/`, `examples/nav-showcase`,
    `crates/mcp/design-server/content/`,
    `crates/mcp/catalog/guides/navigation.md`
  - Depends on: WP-1, and section 5 filled
  - Done when: builds, `lint_project` is clean, T-17 and T-18 pass, and the
    recipe check passes
  - Notes:
    - Follow the idealyst-components skill. `Modal` needs `scrolls = false`
      and `fill = true`, so the outlet has a definite height.
    - `exit_ms` must match the exit it waits for. `Modal`'s are private
      (150 ms for a card, 240 for a sheet). Expose them; don't copy the
      numbers.
    - `Modal` also needs a way to mount at rest (D-13), an `on_back` it hands
      to its portal (D-14), and `accessibility_label` read live (D-17).
      `UiLabels` gains `close` and `back` (D-15).
    - The drawer is a portal with a trap, like `Modal`. The inline region
      is a plain view in the slot. Without `nav.presented` in the layout it
      lands under the page, so say so in its docs.
    - Don't convert `list_detail_adaptive.rs`: its "Select a project" pane
      is a split pane, which an inline region doesn't have. Write
      `list_detail.rs` beside it, with no `is_wide()` in it.

- **WP-5 Android T-20 rework** (#4330, #4331)
  - Implements: BR-11 and UC-7 (Back inside a modal or drawer), BR-20 (the
    trap, on Android)
  - Owns: `crates/backend/android/mobile/` (`RustModalOverlay.kt`,
    `RustStackPresenter.kt`, `imp/primitives/overlay.rs`,
    `modal_confinement_policy.rs`), `docs/accessibility.md`,
    `docs/primitives.md`
  - Depends on: WP-3
  - Done when: the two regression tests pass, the Android target and the
    Kotlin compile, and the failed Android checks of T-20 pass on a device
  - Notes: built 2026-12-30; the device checks are still to run.
    - The overlay takes Back as a key before the Activity's dispatcher, so
      it asks the stacks inside it first
      (`RustStackPresenter.backWithin`), by containment.
    - The trap shuts out every view under the topmost shown modal overlay,
      for every modal portal and not only presented screens.

- **WP-6 iOS T-20 rework** (#4327, #4328, #4329)
  - Implements: UC-2 and BR-14 (the swipe back), BR-19 (focus after a
    crossing), BR-20 (what an inline region holds is reachable)
  - Owns: `crates/sdk/client/navigators/helpers/ios/`,
    `crates/sdk/client/navigators/stack/tests/ios_stack.rs`,
    `crates/backend/ios/mobile/` (`imp/focus_restore.rs`,
    `imp/keyboard.rs`, `key_input_policy.rs`, `imp/a11y.rs` and their
    tests), `crates/runtime/shared/src/accessibility.rs`,
    `docs/accessibility.md`, `docs/accessibility-design.md`
  - Depends on: WP-3
  - Done when: the regression tests pass, the iOS targets compile, and the
    failed iOS checks of T-20 pass on a device
  - Notes: built 2026-12-30; the device checks are still to run.
    - The swipe is older than this feature and no part of the presenter's
      view hierarchy: UIKit's screen-edge recognizer drops touches without
      the digitizer's edge flag, and iOS 26's recognizer for the others was
      off. It now takes touches that start at the window's leading edge.
    - The responder that hears a region's Escape took first responder as the
      region opened, and passed for a field the user had moved to.
    - `Role::labels_a_container` now covers `Region`, so a labelled region
      is a named container on Android too.

At verification: T-9's browser half, T-12 to T-15, then T-20 when Nicho
says a device is free.

## 9 Decisions and questions

- **D-1** Phones get native push plus idea-ui's sheet in the first build,
  with no UIKit sheet. By: Nicho, 2026-12-30, chose "Native push + our
  sheet".
- **D-2** The default threshold is `Lg`. By: Nicho, 2026-12-30, chose "Lg,
  1024 and up". So iPad landscape gets the wide form and portrait pushes.
- **D-3** A shared link on a wide screen opens the detail over its list.
  By: Nicho, 2026-12-30, chose "Detail over its list".
- **D-4** Choosing another row replaces the open detail. By: Nicho,
  2026-12-30, chose "Close to the list".
- **D-5** The framework has no opinion on how the wide form looks. It must
  allow a modal, a drawer from any side and an inline region. By: Nicho,
  2026-12-30, relayed by session f8f45101.
- **D-6** The inline region pulls no split-pane work into this build. Why:
  it uses the one stack and one extra slot in the layout. A split pane also
  needs a second stack with its own history, an empty state, and rules for
  merging the two stacks when it collapses. It could later take the same
  slot. By: author, after reading `SplitView` and the stack handler.
- **D-7** Decided before this spec, on #4302: the name, width over platform,
  a per-route option instead of a new navigator, split pane out, and the
  detail always being a route. By: Nicho.
- **D-8** Screens move between forms; they aren't rebuilt. Why: a rebuild
  loses typed text on every rotation. By: author.
- **D-9** Existing `StackNav` bar fields follow the base screen. Why:
  otherwise every current layout would show the modal's title and a back
  arrow behind the modal. By: author.
- **D-10** The server renders compact form. Why: it is a full page for
  search engines and slow connections, and presenting there would mean
  hydrating a portal around an adopted screen. Cost: a server-rendered
  detail shows as a page until the app starts. By: author.
- **D-11** Escape closes the whole surface and Back goes one step. Why:
  that is what dialogs and browsers each do. By: author.
- **D-12** The spec is approved; the design pass and WP-1 start. By:
  Nicho, 2026-12-30, chose "Approve, start design pass".
- **D-13** `Presented::enter` tells a push from a crossing or a link. Why:
  `Modal` and the drawer play their enter whenever they mount, against
  BR-9. By: manager f8f45101, 2026-12-30, on the design agent's pick.
- **D-14** A portal has an optional `on_back`. Why: Android's modal overlay
  takes system Back itself and calls `on_dismiss`, as for Escape, so Back
  two entries deep would close the surface, against BR-11. By: manager
  f8f45101, 2026-12-30, on the design agent's pick.
- **D-15** "Close" and "Back" are new `UiLabels` fields, with an override
  per presenter. Why: idea-ui-nav has no words of its own, and
  `LayoutLabels` is in a crate that depends on it. By: manager f8f45101,
  2026-12-30, on the design agent's pick.
- **D-16** The ready-made presenters draw their own header row from
  `StackHeaderState`, and `StackHeader` doesn't change. Why: it has no close
  button, no name on its back arrow and an unstyled title. By: manager
  f8f45101, 2026-12-30, on the design agent's pick.
- **D-17** `Modal` reads `accessibility_label` live. Why: read once per open,
  it would keep the first screen's name after a push inside the surface,
  against BR-20. By: manager f8f45101, 2026-12-30, on the design agent's
  pick.
- **D-18** Another row can't replace a detail that locks Back. Why: it would
  drop unsaved work. By: Nicho, 2026-12-30, chose "The click does nothing".
- **D-19** The bar's back arrow does nothing while a detail over its screen
  locks Back. Why: as D-18. By: Nicho, 2026-12-30, chose "Do nothing".

No open questions.

## 10 Alternatives considered

- Built-in modal, sheet and drawer kinds in the core: ruled out by D-5.
- A new list-detail navigator: a second stack to keep in step with URLs,
  links, Robot and native presenters. Ruled out by D-7.
- An outlet inside the list screen: the list would then own its detail, and
  a push on a phone would need a second home for it. The slot in the layout
  gives the same reflow.
- One presenter drawing both the list and the detail: opening it would move
  or rebuild the list, against BR-7.
- Rebuilding the detail on a crossing and restoring it from its query: only
  the state an author put in the URL would survive.
- A callback for "exit finished" in place of `exit_ms`: a presenter that
  forgets it would hold the screen forever.

## Changelog

- 0.1.0 2026-12-30: first draft, with Nicho's answers on phones, threshold,
  links and row to row.
- 0.2.0 2026-12-30: approved by Nicho (D-12).
- 0.3.0 2026-12-30: design filled by Claude Opus 5.6, with mockups. Q-1 to Q-6
  added.
- 0.3.1 2026-12-30: Q-1 to Q-6 settled as D-13 to D-18; Nicho approved the
  edits. BR-12, BR-17, API-2, API-4, API-7, 4.1, T-4 and WP-1, WP-3 and WP-4
  follow them.
- 0.3.2 2026-12-30: WP-1 done (25d730997); its extra files added to its Owns.
  Status Implementing.
- 0.3.3 2026-12-30: API-10 says Leading is left and Trailing right, since the
  framework has no reading direction (WP-4 question).
- 0.3.4 2026-12-30: reviewed, verdict ready, no rework packages. The rules
  didn't change. The review suggests one for the bar's back arrow over a
  detail that locks Back.
- 0.3.5 2026-12-30: that rule added as D-19, in BR-12 and API-6, and built.
- 0.3.6 2026-12-30: T-20 run on an iPad simulator and an Android emulator;
  it failed (see the review). The rules didn't change.
- 0.3.7 2026-12-30: WP-5 added and built (the Android T-20 failures).
  The rules didn't change.
- 0.3.8 2026-12-30: WP-6 added and built (the iOS T-20 failures).
  The rules didn't change.
