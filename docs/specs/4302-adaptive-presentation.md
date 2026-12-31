# 4302 Adaptive presentation

| | |
|---|---|
| Status | Built and [reviewed](reviews/4302-adaptive-presentation.md), and so are the default detail ([review](reviews/4340-default-detail.md)) and fragment addresses ([review](reviews/4356-fragment-addresses.md)). The T-20 checks that failed passed on 2026-12-31. #4342 (BR-13 on Android) is fixed and not yet run on a device. Open: #4333, T-32 and WP-R1 (#4385), which doesn't hold a release |
| Version | 0.8.2. The default detail (#4340: BR-25 to BR-34, WP-7) and fragment addresses (#4347: BR-35 to BR-42, WP-8) are built and reviewed. T-32 waits for a device session |
| Author | Adaptive presentation spec session (Opus), 2026-12-30 |
| LumiTask | [#4302](https://lumitask.app/lumi/idealyst/t/4302) |
| Design | Section 5, UI-1 to UI-3. [Mockups](https://claude.ai/artifact/JLoQ6YMFMCxPsohAfeh5Ak), private to Nicho |
| Estimate | About 8 h of agent time (WP-1 2.5, WP-2 1.5, WP-3 2, WP-4 2), builds and tests included, plus 1.5 h review. Device checks need Nicho's Mac and are extra. WP-7 adds about 3 h, plus 0.5 h review. WP-8 adds about 4 h, plus 0.75 h review. |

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
- A stack can name a detail that shows beside its list from the start on a
  wide screen, such as the first settings category (#4340).
- An adaptive screen's address keeps the page it is open over:
  `/chat#settings/profile` (#4347).

**Non-goals.**
- A split pane (iPad Mail): two panes that are always there, each with its
  own history. The model leaves room for it (D-6).
- A UIKit sheet or an Android bottom-sheet presenter (D-1).
- Presenting swap navigator routes. A tab can hold a stack that presents.
- Drag to dismiss in the ready-made presenters. `Presented::back` and
  `dismiss` are enough for an author to build it.
- Shared-element transitions between a row and its detail.
- A default detail picked at run time, such as the first message once an
  inbox has loaded. The default is fixed when the stack is built.
- An app's own text format for the fragment. It is the route's path, which
  the app already chooses.
- App state in the fragment that belongs to no adaptive screen.
- An adaptive screen that is left out of the address altogether.
- Reading the current address on a platform with no address bar.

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
- **Default detail**: a detail the stack shows beside its list while
  nothing else is open there (BR-25). While it shows, it is the front screen
  and its list is beneath, but the top entry and the URL are still the
  list's.
- **Wide** and **compact**: at or above the route's threshold, and below it.
- **Adaptive screen**: an entry above the root whose route has a presenter
  at some width. It is one at every width, pushed or in a surface.
- **Page**: what the address's path names: the screen beneath the adaptive
  ones, with whatever its nested navigators show.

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
  URL, unless the app chose BR-32 or BR-34, or a default detail is written in
  the address (BR-40).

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

**Default detail** (#4340)

- **BR-25** A stack MAY name one default detail: a route and its params. It
  MUST show in its route's surface exactly while both hold:
  - its list is the top entry. The list is the route BR-22 puts beneath the
    default.
  - its route has a non-modal presenter at the current width.

  So it opens with the list, when the window widens, and when the detail
  over it closes. The app checks no width.
- **BR-26** The default is not an entry. Showing or hiding it MUST NOT change
  the stack, its depth, the URL or the browser history (D-23). BR-32 and
  BR-34 are the exceptions, each an app's own choice. BR-40 is a third, for
  the URL alone.
- **BR-27** While it shows, it is the front screen for keys, nested
  navigators and the back lock (BR-12). It has nothing to pop: `dismiss` and
  `back` do nothing, and Escape and Back go to whatever is outside the stack,
  as they do from a bare list. If it locks Back, system Back does nothing.
- **BR-28** Choosing another row opens it in the same surface as an ordinary
  entry. Back or Escape pops that entry and the default shows again, unless
  the app chose BR-33. Choosing the default's own row while it shows does
  nothing.
- **BR-29** Narrowing hides the default and leaves the bare list, unless the
  app chose BR-32. Its screen MUST stay mounted, hidden, until its list leaves
  the stack, under both retentions. Widening shows the same screen again.
  While another detail covers it on a wide screen, it follows the stack's
  retention like any covered entry.
- **BR-30** When the default's own path goes on the stack over its list (its
  row pressed on a phone, or a `push`), the entry MUST take the default's
  live screen. When that entry is popped on a wide screen, its screen becomes
  the default again. Neither rebuilds it. A different query changes only the
  query, as a replace with the same path does today.
- **BR-31** The default mounts at rest (`Presented::enter` is false) and MUST
  NOT take focus. The server and the first client frame show the bare list
  (BR-24). The default comes in the first animation frame.
- **BR-32** `push_when_narrowed(true)`: narrowing with the default showing
  MUST make it an ordinary entry instead of hiding it, with its live screen,
  unanimated. The URL becomes the default's, with a history entry, so Back
  goes to the list. Widening leaves the entry in place, unless BR-34 folds
  it.
- **BR-33** `back_leaves(true)`: a detail opened over the default takes the
  list's place in the browser history.
  - On a wide screen, Back and Escape on that detail go to whatever is
    outside the stack, as from the default. Entries above it still pop first.
    Where the list isn't the stack's first screen, Back goes to the screen
    under the list, and Escape does what it does on the list: in a surface it
    closes it, on a page nothing.
  - After narrowing, the bar's arrow and the native Back still go to the
    list. Browser Back skips it, since its history entry is gone.
  - A detail opened on a phone, or by a cold link, isn't affected.
- **BR-34** `fold_own_link(true)`: on a wide screen, an entry for the
  default's own path that is on top, directly over the list, MUST become the
  default (BR-30), and the URL goes back to the list's as in a pop. This
  covers a link, a reload, a `push` and a widening. The browser's Forward
  entry this leaves does nothing, since going there folds again.

**Addresses** (#4347)

| On screen | Address today | Address with this change |
|---|---|---|
| Settings over Chat, Profile picked | `/settings/profile` | `/chat#settings/profile` |
| The same over Files, sorted by name | `/settings/profile` | `/files?sort=name#settings/profile` |
| Settings over Chat, Profile showing as the default | `/settings` | `/chat#settings/profile` |
| Project 42 over the project list | `/projects/42` | `/projects#projects/42` |
| Project 42, its route opted out | `/projects/42` | `/projects/42` |

Today an adaptive screen's path takes the page's place. The running app still
knows the page beneath, but a reload or a shared link doesn't: it gets the
parent by path, or the initial screen (BR-22). So Settings opened over Files
comes back over Chat.

Where a rule or use case above gives an adaptive screen's URL as a path, these
rules decide how it is written.

- **BR-35** An adaptive screen MUST be written in the fragment, as its own full
  path without the leading slash, and its query after that:
  `/files?sort=name#settings/profile?tab=photo`. The page's path and query MUST
  stay in front, unchanged.
  - The form is the same at every width.
  - With several adaptive screens open, the fragment names the front one, as
    the path does today. Navigators inside it extend its path.
  - A route with no presenter that is pushed from one is a page: its own path,
    no fragment.
- **BR-36** A route MAY opt out (API-15). Its path then takes the page's place,
  as today. A route whose full path begins with a parameter (`/:slug`) is
  always written that way, since in the fragment it would match any anchor.
- **BR-37** Opening an address with an adaptive screen MUST put that screen
  over the page the path names, at every width. The page takes the place of
  BR-22's parent. Presented parents between the two are still put there. This
  holds for a cold link, a warm link, a reload and `navigate`, on every
  platform.
  - A warm link to a page alone goes on top of an open adaptive screen, as a
    link goes on top of any other screen. It doesn't close it.
- **BR-38** An adaptive screen's own path MUST still open it, over the parent
  BR-22 gives. The address is then rewritten to BR-35's form with no added
  history entry beyond BR-23's.
- **BR-39** History works as before: opening adds one entry, replacing replaces
  it, and Back closes. Back and Forward between `/files` and `/files#settings`
  close and open Settings. If the page beneath changes while an adaptive screen
  stays on show over it, the path changes and the fragment stays.
- **BR-40** A default detail MUST be written in the fragment while it shows, if
  its list is itself in the fragment. An app MAY turn that off, or turn it on
  for a list that is a page (API-16).
  - The address changes in place when the default shows or hides, a resize
    included, with no history entry.
  - Its address is the same as that of an entry for its path, so BR-34 applies
    whatever `fold_own_link` says. On a compact window such a link pushes it.
- **BR-41** The server and the first client render show the page alone, since a
  server never receives the fragment. The adaptive screen opens at rest
  (`Presented::enter` is false) in the first animation frame. Native opens it
  at once.
- **BR-42** Adaptive screens and in-page anchors share the fragment:
  - A fragment that is the path of an adaptive route, not opted out, that can
    open over the page opens it. Any other fragment is an anchor name, as today.
    It opens nothing and MUST be left in the address as it was.
  - Both at once is `#settings/profile;photo`: open Profile, then scroll to
    `photo`. Scrolling to an anchor MUST NOT drop the adaptive screen from the
    address.
  - An app that presents nothing sees no change.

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

- **UC-10 Settings, wide** (#4340)
  - Actor: a person at a desktop browser.
  - Starts with: `/projects`. The app presents `/settings` as
    `adaptive(modal)`. Inside it a stack holds the category list and presents
    each category as `adaptive(inline)`, with General as its default.
  - Steps: open Settings; press Back.
  - Result: the modal opens with the list and General beside it, and the
    General row is marked. The URL is `/settings`. Back closes the modal and
    the URL is `/projects`. Escape does the same.
  - Fails when: General locks Back → choosing another row does nothing, and
    so does Android Back.
- **UC-11 Settings, phone** (#4340)
  - Actor: a person on a phone.
  - Steps: open Settings; tap General; go back twice.
  - Result: the bare list as a full screen, then General pushed at
    `/settings/general`, then the list, then the screen Settings was opened
    from.
- **UC-12 Another category** (#4340)
  - Actor: as UC-10, with General showing.
  - Steps: choose Notifications; choose Security; press Back twice.
  - Result: each replaces the one before in the same region, at
    `/settings/notifications`, then `/settings/security`. The first Back shows
    General at `/settings`. The second closes the modal.
  - With `back_leaves(true)`: the first Back closes the modal.
- **UC-13 Resize with the default open** (#4340)
  - Actor: a person with an iPad, half-way through a field in General.
  - Steps: rotate to portrait; rotate back.
  - Result: portrait shows the bare list. Back in landscape, General is there
    with the text as it was. Tapping General in portrait pushes that same
    screen, text included.
  - With `push_when_narrowed(true)`: portrait shows General as a pushed
    screen, text included, and Back shows the list.
- **UC-14 Links to Settings** (#4340)
  - `/settings`, opened cold: wide shows the list with General. Narrow shows
    the list.
  - `/settings/security`: as UC-5. Back shows the list, with General on a wide
    screen.
  - `/settings/general`: as UC-5. On a wide screen the first Back only changes
    the URL to `/settings`, since the same screen is then the default. With
    `fold_own_link(true)` the URL becomes `/settings` as the default comes in,
    and one Back leaves.

- **UC-15 Settings over any page** (#4347)
  - Actor: a person at a desktop browser.
  - Starts with: `/files?sort=name`. Settings is UC-10's, with Profile as its
    default.
  - Steps: open Settings; choose Security; reload; press Back twice.
  - Result: the address is `/files?sort=name#settings/profile`, then
    `/files?sort=name#settings/security`. The reload shows Security over Files,
    still sorted by name. Back shows Profile, then closes Settings.
- **UC-16 That link on a phone** (#4347)
  - Actor: a person who is sent `/files?sort=name#settings/security`.
  - Result: Files for one frame, then Security as a pushed screen. The app's
    Back shows the category list, then Files. In the native app the same link
    does the same, without the frame of Files.
  - Fails when: the fragment names no adaptive route → Files opens, and the
    fragment is treated as an anchor name.
- **UC-17 A public project page** (#4347)
  - Actor: an app author whose project pages are shared and indexed.
  - Steps: set `in_fragment(false)` on the project route.
  - Result: `/projects/42`, rendered by the server, as today.
- **UC-18 A section inside a detail** (#4347)
  - Actor: a person in Settings, Profile, who presses a link to its Photo
    section.
  - Result: it scrolls, and the address is `/chat#settings/profile;photo`.
    Opened elsewhere, that address does both.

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
- **DB-5 `StackEntry`** gains a flag for the default detail (BR-25). A flagged
  entry is at most the last one, and nothing that counts, lists or publishes
  the stack includes it (BR-26). A second flag marks an entry that took the
  list's place in the history (BR-33).
- **DB-6 Remote codec**, for the default detail: `Node::StackNavigator` gains
  `default_detail`, `WireStackNav` gains `front_path` and `WirePresented`
  gains `keeps_open`. `CODEC_VERSION` goes up by one, with a line in its list.

- **DB-7 Remote codec**, for fragment addresses: `WirePresentation` gains
  `in_fragment` and `WireDefaultDetail` gains an optional `in_fragment`.
  `CODEC_VERSION` goes up by one, with a line in its list. The browser history
  tag (DB-3) doesn't change.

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

- **API-11 `StackBuilder::default_detail(DefaultDetail)`** (#4340), and the
  same on `StackNavigatorBuilder`

  ```rust
  StackNavigator::new(&CATEGORIES)
      .screen(CATEGORIES, |_| ..)
      .screen(CATEGORY, |c: CategoryId| ..)
      .present(CATEGORY, Presentation::adaptive(present::inline(Edge::Trailing)))
      .default_detail(DefaultDetail::new(CATEGORY, CategoryId::GENERAL))
  ```

  ```rust
  DefaultDetail::new<P: RouteParams>(route: Route<P>, params: P)
      .push_when_narrowed(true)   // default false: the bare list
      .back_leaves(true)          // default false: back to the default first
      .fold_own_link(true)        // default false: the first Back changes the URL
  ```

  | Option | Off, the default | On |
  |---|---|---|
  | `push_when_narrowed` | Narrowing shows the bare list. Typed text is kept while the list is on the stack | Narrowing pushes the detail that was showing (BR-32) |
  | `back_leaves` | Back from another detail shows the default, then leaves | Back from it leaves at once (BR-33) |
  | `fold_own_link` | A link to the default's own path is an entry like any other | On a wide screen it becomes the default, at the list's URL (BR-34) |

  - The options are independent, and any combination is valid.
  - `StackNavigatorPrim` gains `default_detail: Option<DefaultDetail>`. It
    holds the route's name, the URL from `params.to_path` and the three
    options. The screen builds from the URL, as a cold entry does.
  - A second call replaces the first.
  - Errors: panics in debug builds, and is ignored in release ones, when the
    route has no `.screen(..)`, or its presentation has no non-modal
    presenter at any width. A modal default would open by itself and couldn't
    be closed.
  - Serves: UC-10 to UC-14, BR-25, BR-32 to BR-34. Decided in D-20, D-21 and
    D-24.

- **API-12 `front_path: Signal<String>`** on `StackNav` and `StackContext`
  (#4340)
  - The full path of the front screen: the default's while it shows, else
    `active_path`. A list marks its open row with it.
  - `active_path`, `active_route`, `query` and `depth` leave the default out
    (BR-26).
  - `ScreenNav::is_front`, `is_shown` and `active_query` follow it, so the
    default counts as front and its list as beneath (BR-27).
  - Serves: UC-10, UC-12.

- **API-13 `Presented::keeps_open: ReadSignal<bool>`** (#4340)
  - True while the default shows, and while closing the surface would bring it
    back or leave the stack (BR-33). A presenter SHOULD then draw no close
    button. The ready-made ones don't draw it.
  - Serves: UC-10, UC-12.

- **API-14 Robot snapshot** (#4340): `visible` includes the default's path.
  `stack` and `depth` don't.
  - Serves: BR-26.

- **API-15 `Presentation::in_fragment(bool)`** (#4347)

  ```rust
  .present(SETTINGS, Presentation::adaptive(modal))                       // /chat#settings
  .present(PROJECT, Presentation::adaptive(inline).in_fragment(false))    // /projects/42
  ```

  - Default true. No effect on `Presentation::push()`.
  - Errors: `in_fragment(true)` on a route BR-36 keeps in the path panics in
    debug builds and is ignored in release ones.
  - Serves: UC-15, UC-17, BR-35, BR-36.

- **API-16 `DefaultDetail::in_fragment(bool)`** (#4347)
  - Unset, it follows the list: on when the list is in the fragment, off when
    the list is a page (D-29).
  - Independent of API-11's three options, except that where it is on,
    `fold_own_link` has no further effect (BR-40).
  - Serves: UC-15, UC-16, BR-40.

- **API-17 Addresses at the URL-sync seam** (#4347)
  - One new module in the vocabulary, `handlers/nav_address.rs`, holds the only
    code that knows the form: split an address into page, adaptive path and
    anchor, and put one together. Web's URL sync, inbound links and the Robot
    use it.
  - `NavCommand`, `active_path`, `front_path`, `query`, `active_query()` and
    `screen_state` keep giving a screen's own path and query. No screen or
    layout reads the fragment.
  - `NavSyncRegistration` gains a predicate that says whether a path is an
    adaptive screen this navigator writes in the fragment, and whether the
    navigator itself sits inside one. `UrlSyncService` gains
    `current_fragment`, defaulting to `None`.
  - Also in the seam, since nested navigators, defaults and first visits need
    them: `NavSyncRegistration::{tree, default_detail, from_link}`,
    `UrlSyncService::{default_address, opened}`, `DefaultAddress` and
    `FragmentSource`.
  - Serves: BR-35 to BR-42.

- **API-18 Links** (#4347)
  - `navigate`, `inbound_link::launch` and `deliver`, and the Robot's
    `open_link` take the new form. The input stays a string.
  - A route link's `href` stays the route's own path (`/projects/42`), which
    BR-38 opens. Crawlers and pages without script can still follow it.
  - `deep_link::DeepLink::fragment` gives the fragment as written, adaptive
    path included.
  - Serves: UC-16, UC-18, BR-37, BR-38, BR-42.

- **API-19 Robot snapshot** (#4347): `href`, documented as what the address
  bar shows for the navigator's screen, follows BR-35: the page, then the
  fragment. It is the same on platforms with no address bar. `active_path` and
  `query` don't change.
  - Serves: BR-35.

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
- Back arrow: only while `depth` is above 1. Close: always, except while
  `keeps_open` is true (API-13).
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
| Default detail, or a detail over one | Title, and no close button (API-13). Back arrow as usual |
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
| UC-10, UC-12 | UI-1, UI-3 | The modal opens with the list and General already side by side. Another category swaps the region's content in place |
| UC-11 | none of these | The bare list, then a pushed screen |
| UC-13 | UI-3 | The region goes and the list fills the screen, then the other way round. No animation |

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
    out; a sheet slides, 350 ms in and 280 ms out.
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
  A default detail hidden by narrowing keeps one screen mounted (BR-29). A
  stack that names no default pays nothing for it.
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
- Default detail (#4340): opt-in per stack, with no flag. `StackNav`,
  `StackContext` and `StackNavigatorPrim` gain a public field each, as above.
  Docs: the same guide, `docs/primitives.md`, `docs/deep-links.md`,
  `docs/ssr.md`, the two design skills, and a new `settings_categories.rs`
  recipe.

- Fragment addresses (#4347):
  - Search and sharing: a server, a crawler and a link preview see only the
    page. A detail that must be indexed or previewed sets `in_fragment(false)`.
    Some mail and redirect services drop fragments, and the link then opens the
    page.
  - Privacy: the fragment isn't sent to servers, so it stays out of access
    logs. It is in browser history and copied links. It is untrusted input like
    the path.
  - Existing data and users: no migration. Every path link made so far still
    opens (BR-38).
  - CrewForge's approved spec 4343 is written against version 0.6.1 of this
    one. Its record, people, position and settings details would get fragment
    addresses unless their routes opt out. That touches its rules on old URLs
    (its BR-6), on the period in every accounting URL (its BR-7), and its
    `fold_own_link(true)` defaults. CrewForge decides per route before it
    builds.
  - Rollout: no flag. #4302 looks unreleased from the changelog and the release
    commits. Recommended, not a rule: release #4302, #4340 and WP-8 together,
    so apps never see the default form change between two releases.
  - Native: there is no address bar. The fragment matters in deep links and in
    the Robot snapshot, and means the same there.
  - `idealyst dev` with the app on the dev side doesn't sync the address bar
    today, and sends the app only the path. A fragment typed there opens the
    page. Not changed here.
  - Docs: the navigation guide, `docs/primitives.md` (Navigation and In-page
    anchors), `docs/deep-links.md`, `docs/ssr.md`, the two design skills and
    the `settings_categories.rs` recipe.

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

Default detail (#4340). In `navigator_presentation.rs` unless noted.

- **T-21** Wide: the stack opens with the list and the default. The depth is
  1, `active_path` is the list's, `front_path` the default's, `enter` is
  false and focus hasn't moved. Proves: UC-10, BR-25, BR-26, BR-31. Level:
  unit, with the outlet swap and with the fake native container. Passes when:
  all hold and no URL-sync call is made.
- **T-22** Compact: the stack gives the same host operations as one with no
  default. Proves: UC-11, BR-25. Level: unit. Passes when: the recorded
  operations are equal.
- **T-23** Crossing `Lg` down and up keeps the default's build count at 1 and
  a signal's value, under both retentions. With its row pressed while compact,
  the pushed entry has the same node. Popped while wide, it is the default
  again. Popping the list disposes a hidden default. Proves: UC-13, BR-29,
  BR-30. Level: unit. Passes when: build count stays 1, no URL-sync call is
  made by a crossing, and cleanup runs once.
- **T-24** `show` and a list link to another detail give depth 2 in the same
  surface. A second one keeps depth 2. Back gives depth 1 and the default. To
  the default's own path both do nothing while it shows. While the default
  locks Back neither replaces it. Proves: UC-12, BR-27, BR-28. Level: unit.
  Passes when: depths and the surface count match.
- **T-25** A stack with a default inside a modal surface of another stack:
  Escape closes the modal, and so does system Back. Steps pushed in a stack
  nested in the default pop first. With the default locked, system Back does
  nothing. Proves: UC-10, BR-27. Level: unit. Passes when: one press does one
  thing.
- **T-26** The server renders the bare list, hydration adopts it with no
  mismatch, and the default comes in the first frame. Proves: UC-14, BR-31.
  Level: integration, in the stack SDK's `ssr.rs` and `hydration_web.rs`.
  Passes when: the list's build count stays 1.
- **T-27** Cold links on a wide window: to the list, to another category and
  to the default's own path. Proves: UC-14, BR-22, BR-25, BR-30. Level: unit,
  in `inbound_links.rs`. Passes when: the stack paths are UC-5's, and Back
  from the last two shows the default.
- **T-28** Browser: open Settings from `/projects`, choose two categories and
  press Back twice. Proves: UC-10, UC-12, BR-26. Level: integration. Passes
  when: the URL is `/settings`, then `/projects`, and showing the default
  added no history entry.
- **T-29** The ready-made inline region draws no close button while
  `keeps_open`, and draws one in a stack with no default. Proves: API-13.
  Level: unit, in `idea-ui-nav/tests/present.rs`. Passes when: the
  accessibility tree matches.
- **T-30** `default_detail` panics in debug for a route with no screen, one
  with no presentation and one with only a modal presenter. Proves: API-11.
  Level: unit. Passes when: each panics, naming the route.
- **T-31** A remote bundle's default opens, is covered, comes back and
  crosses. Proves: DB-6. Level: unit (`remote_attr.rs`). Passes when: it
  matches T-21, T-23 and T-24.
- **T-32** By hand, on Nicho's go: UC-13 on an iPad, and UC-10's Back on an
  Android tablet. Proves: UC-10, UC-13. Level: e2e. Passes when: each matches
  its use case.
- **T-33** `push_when_narrowed`: narrowing with the default showing gives
  depth 2 with the same node, unanimated in the fake native container, and
  one `Push` to URL sync. Pop gives the list. Widening keeps depth 2. With
  another detail over the default, narrowing changes nothing else. Proves:
  BR-32, UC-13. Level: unit. Passes when: all hold.
- **T-34** `back_leaves`: Escape and system Back on a picked detail close the
  modal around the stack. An entry above the detail pops first. After
  narrowing, the layout's `pop` gives the list. In a browser, Back from
  `/settings/security` gives `/projects`, and after narrowing and an in-app
  pop the address is `/settings`. Proves: BR-33, UC-12. Level: unit, plus
  integration for the browser half. Passes when: one press does one thing and
  the URLs match.
- **T-35** `fold_own_link`: a cold link to the default's path on a wide window
  gives depth 1, the list's URL and the default, whose screen was built once.
  On a compact one it gives depth 2 until the window widens. Proves: BR-34,
  UC-14. Level: unit in `inbound_links.rs`, plus integration for the address.
  Passes when: depths, URL and build count match.

Fragment addresses (#4347).

- **T-36** The address functions: page and adaptive path, each with and without
  a query, the root page, an anchor alone, both, and a `;` inside a query.
  Proves: BR-35, BR-42. Level: unit, in `nav_address.rs`. Passes when: each
  splits as BR-35 says and joins back to the same text.
- **T-37** `/files?sort=name#settings/security` in an app with a tab navigator
  under a root stack: cold and warm, wide and compact, with a URL-sync service
  and without one. Proves: UC-15, UC-16, BR-37. Level: unit, in
  `inbound_links.rs`. Passes when: Files is the page with its query, Settings
  and Security are over it, and the innermost navigator's `href` is the link.
- **T-38** `/projects/42` with the route in the fragment and opted out, and a
  `/:slug` route. Proves: UC-17, BR-36, BR-38. Level: unit. Passes when: the
  stack is T-11's each time, and only the first is rewritten.
- **T-39** With an adaptive route registered: `#team` still scrolls, an unknown
  fragment stays as it was, `#settings/profile;photo` opens and scrolls, and an
  anchor pressed inside Profile keeps `settings/profile`. Proves: UC-18, BR-42.
  Level: unit, in `nav_anchors.rs`, whose existing tests pass unchanged. Passes
  when: offsets and addresses match.
- **T-40** A default whose list is in the fragment is written while it shows,
  taken off by narrowing and put back by widening. A link to it is the default
  on a wide window and an entry on a compact one. With `in_fragment(false)`,
  and with a list that is a page, the address is the list's. Proves: BR-40.
  Level: unit. Passes when: depths and addresses match and only replaces reach
  URL sync.
- **T-41** Browser: UC-15's steps, then Forward twice, then a tab change under
  a non-modal surface. Proves: UC-15, BR-39. Level: integration. Passes when:
  the address, the screens and `history.length` match after each step, and the
  reload adds no entry.
- **T-42** The server renders the page for a request to `/files`, the browser
  is at `/files#settings`, hydration adopts it with no mismatch and Settings
  comes in the first frame. Proves: BR-41. Level: integration, in the stack
  SDK's `hydration_web.rs`. Passes when: the page's build count stays 1.
- **T-43** A remote bundle's `in_fragment` values cross. Proves: DB-7. Level:
  unit (`remote_attr.rs`). Passes when: T-38's and T-40's addresses match.

T-12, T-13, T-28, T-34 and T-35 keep their steps. The addresses they expect
change to BR-35's form.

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
  - Notes: built 2026-12-30; the device checks passed 2026-12-31.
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
  - Notes: built 2026-12-30; the device checks passed 2026-12-31.
    - The swipe is older than this feature and no part of the presenter's
      view hierarchy: UIKit's screen-edge recognizer drops touches without
      the digitizer's edge flag, and iOS 26's recognizer for the others was
      off. It now takes touches that start at the window's leading edge.
    - The responder that hears a region's Escape took first responder as the
      region opened, and passed for a field the user had moved to.
    - `Role::labels_a_container` now covers `Region`, so a labelled region
      is a named container on Android too.

- **WP-7 Default detail** (#4340, 3 h)
  - Implements: DB-5, DB-6, API-11 to API-14, BR-25 to BR-34, UC-10 to UC-14
  - Owns: `crates/runtime/vocabulary/src/handlers/navigator.rs`,
    `src/handlers/navigator/present.rs`, `src/prims/{navigator,portal}.rs`,
    `src/builders/navigator.rs`, `src/remote/{mod,host,bundle}.rs`,
    `src/robot.rs`, their tests, `crates/sdk/client/navigators/stack/`
    (`src/lib.rs`, `tests/`), `crates/streaming/spike/tests/remote_attr.rs`,
    `crates/ui/idea-ui-nav/src/present/`, `crates/ui/idea-ui-nav/tests/present.rs`,
    new `crates/mcp/design-server/content/recipes/settings_categories.rs`,
    `CHANGELOG.md`, and the docs section 6 names. For T-28, T-34 and T-35's
    browser halves, the tests in `crates/backend/web/src/newcore_url_sync.rs`,
    whose code shouldn't need to change
  - Depends on: WP-1 to WP-6, all landed
  - Model: Sonnet (`routine`), one session. One package, since every part
    rests on the same flag and the presenter change is one condition.
  - Done when: the packages build, `lint_project` is clean, and T-21 to T-25,
    T-27, T-29 to T-31 and the unit halves of T-33 to T-35 pass. T-26, T-28
    and the browser halves run at review. T-32 waits for
    Nicho.
  - Notes:
    - Keep the default as the last `StackEntry` in `StackShared::stack`, with
      a `default: bool`. `plan()` and `settle()` then draw, move and close it
      with no change. Don't write a second path beside `settle`.
    - Write one function that decides whether the default belongs on top
      (BR-25), and call it in three places: in `before_commands` once `at` has
      the new breakpoint and before the plans are compared, at the end of
      `present`'s command loop, and in `seat_initial` before
      `seat_presented`. `projected()` needs the same answer, or `presents()`
      sends a pop down the plain path and the default never comes back.
    - Take the flagged entry off before running a step's commands. Pops then
      count only real entries, and a `show` over the default is a push.
    - These read `stack.len()` or `.last()` and must skip the flagged entry:
      `publish_depth`, `sync_mirrors`, `pop_inner`, `link_parents`,
      `StackBackFallback`, the robot snapshot's `stack`, and `seeded_paths`
      and `depth` in `NavSyncRegistration`. These must see it: `front_locked`,
      `front_locks`, `sync_presented_chrome`.
    - `back_override` returns `None` when the default is all that is open, or
      Android's Back stops there and never closes the modal around it. The
      exception is a default that locks Back.
    - Its Escape registration (`prepare_seat`) must count as not live while
      the entry is flagged, so Escape reaches the modal. Read the flag when
      Escape comes, since BR-30 can clear it. A default that locks Back keeps
      the registration live, so Escape does nothing (D-26).
    - BR-30 is setting or clearing the flag. The entry, its seat and its node
      stay, and `settle` finds nothing to move.
    - BR-32 clears the flag in `before_commands`, before the plans are
      compared, so `settle` sees one crossing and stays unanimated. BR-34 sets
      it there, and after a step's commands. Neither goes through the queue,
      so tell URL sync directly: `sync.before` with the `Push` or `Pop` it
      stands for. All its bookkeeping happens in that call.
    - BR-33: when a detail opens over the flagged default, pass URL sync a
      `Replace` in place of the `Push`, and mark the entry. Popping a marked
      entry passes a `Replace` with the list's URL and query in place of the
      `Pop`: URL sync has no entry recorded below it, so a `Pop` would leave
      the address as it was.
    - A marked entry on a wide screen passes Back and Escape on as the default
      does: `back_override`, `StackBackFallback` and its Escape registration.
      Its lock still holds.
    - Build it in two steps, the defaults first (T-21 to T-31) and then the
      three options. The options only add to places the first step made.
    - Hidden by narrowing, the entry waits in a slot on `Presenting`. Drop it
      with `retire` when the list's entry goes. Its `is_shown()` is false
      there, so its portals hide.
    - Write `front_path` wherever `active_path` and `beneath` are written,
      `mirror_beneath` included. Later, the list's portals would hide and show
      again.
    - `ScreenNav` finds the front screen by comparing paths with
      `active_path`. On a presenting stack compare with `front_path`, and give
      the default its own query, not the list's.
    - `show` and `follow_link` must do nothing for the default's own path and
      query while it shows (BR-28). `with_showing` alone doesn't cover it: only
      a link with an anchor asks it.
    - In the recipe, give the modal more room: `ModalOptions { width: 960.0, ..}`.
      The inline region takes at most half its container, and half of 640 is
      narrow for a settings form.
    - `CODEC_VERSION` is 36 today. Take the next free number.

- **WP-8 Fragment addresses** (#4347, 4 h)
  - Implements: DB-7, API-15 to API-19, BR-35 to BR-42, UC-15 to UC-18
  - Owns: new `crates/runtime/vocabulary/src/handlers/nav_address.rs`;
    `src/handlers/{mod,navigator,nav_anchor}.rs`,
    `src/handlers/navigator/present.rs`, `src/prims/navigator.rs`,
    `src/remote/{mod,host,bundle}.rs`, `src/robot.rs` and their tests;
    `crates/backend/web/src/{newcore_url_sync,url_provider}.rs`;
    `crates/sdk/client/navigators/stack/` (`src/lib.rs`, `tests/`);
    `crates/sdk/client/navigators/swap/tests/`;
    `crates/streaming/spike/tests/remote_attr.rs`; the recipe and docs section
    6 names; `CHANGELOG.md`
  - Depends on: WP-7, landed and reviewed. It edits the same files.
  - Model: Opus, one session. Browser history, hydration and nested navigators
    meet here, and a wrong guess shows up only as a bad Back press.
  - Done when: the packages build, `lint_project` is clean, T-36 to T-40 and
    T-43 pass, and the unit tests of WP-1 to WP-7 pass with only addresses
    changed. T-41, T-42 and the browser tests run at review.
  - Notes:
    - Keep the navigators working in screen paths. `NavEntry::active_owned` and
      its `history` stay the front screen's path, so `/projects#projects/42` is
      still `/projects/42` in all of that bookkeeping. Convert only where
      `newcore_url_sync.rs` writes an address or reads one.
    - Finding the opener: from the root navigator down, the first whose route
      for the fragment's path is adaptive and in the fragment. That navigator
      reads the page path for its base and the fragment for the entry over it.
      Navigators inside the adaptive screen read the fragment's path. All
      others read the page's. Tell a navigator which it is through context set
      while the entry's screen builds. A path prefix isn't enough: in
      `/settings#settings/security` both halves share one.
    - To write, keep the current path and query and replace the fragment. Work
      it out when the operation is applied, not when it is queued: `show` from
      two deep queues a Pop and a Replace, and until the Pop lands the address
      is the old one. `show_fragment` reads `pathname()` too early today and
      drops an adaptive path; both need the same fix.
    - A page change keeps the fragment only while the opener stays on show: it
      is an ancestor of the navigator that moved. Otherwise drop the fragment.
    - On Replace, a page front that becomes an adaptive one needs the address of
      the entry below it, nested part included. Record the whole address in
      `HistoryEntry` when an entry is covered.
    - `handle_popstate` gets the path and query only. Pass the fragment too. A
      landing on an entry with our tag is a walk. An untagged one, such as an
      edited address or a plain `#x` link, is a new link, and with a fragment
      no route claims it changes nothing.
    - Coming back to `/chat#settings/profile` where Profile was the default: the
      list is the target. Whether the default shows is the stack's own answer,
      and it then corrects the address. Don't push Profile.
    - `settle_landing` compares the landing with the popped-to screen. Compare
      after conversion, or every pop after a reload rewrites the address.
    - Forward or a jump can land on an adaptive screen whose page isn't beneath.
      Move the page's navigators first, then open.
    - First visit: claim the boot entry with the page's address, then push the
      full one when the adaptive screen opens, whichever navigator opens it.
      Today only a root navigator seeds entries. A reload (`LOADED_TAGGED`)
      claims the full address and adds none.
    - Hydration: the page must be the whole first client render, so the opener
      waits for the frame in which it first reads the breakpoint (WP-1's note).
      The width is known by then, so a link to the default goes straight to the
      default, or to an entry, with no fold.
    - BR-32 with the default in the address: replace the current entry with the
      list's address first, then push the default's. Otherwise Back lands on an
      address that names the default.
    - `nav_anchor::read_launch` arms the launch fragment as an anchor. When a
      navigator claims it, arm only the part after `;`, or nothing. A navigator
      that mounts late, after its data, can still claim one until the next
      navigation, as an anchor can.
    - `split_fragment` percent-decodes. Match routes on the raw text, as paths
      are. Write a `;` in the path or query as `%3B` and undo only that.
    - Native cold start: `inbound_link::launch` seeds the path without the
      fragment. Read the fragment from `launch_url()`.
    - `settings_categories.rs` and the guides describe path addresses once WP-7
      lands. Update them. The guide's "Scroll position" section also says a
      `#fragment` doesn't scroll to an anchor, which stopped being true with
      #3864. Correct it.
    - Take the next free `CODEC_VERSION`.

### Rework

From the [review of WP-8](reviews/4356-fragment-addresses.md).

- **WP-R1 Browser Back inside a cold nested stack** (#4385, 1.25 h)
  - Implements: UC-14, for the browser's Back
  - Owns: `crates/backend/web/src/newcore_url_sync.rs` and its tests,
    `docs/deep-links.md`
  - Depends on: WP-8, reviewed
  - Model: Opus
  - The gap: a cold `/settings/security` or `/files#settings/security` is two
    entries, the page and Security. The app's Back shows the list. The
    browser's Back closes Settings, because the stack inside Settings has no
    entry for the list it seated.
  - Do: `record_inside` keeps the screens it seated, and `opened` (and the
    nested branch of `seed_history`) pushes an entry for each between the page
    and the front screen. Mark those steps `Below::Entry`. A reload and a
    history walk still add none. Where the list has a default, its entry reads
    as the default does (BR-40).
  - Done when: a browser test opens both addresses cold, and Back shows the
    list, then the page; a reload in between adds no entry; and the existing
    browser tests pass.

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

- **D-20** The default is named on the stack builder, not in the route's
  `Presentation`. Why: one route often serves every category
  (`/settings/:category`), so the default needs params, and `Presentation`
  isn't typed by them. A stack also has one default, which per-route options
  couldn't promise. By: author.
- **D-21** The default stays clear of the split pane (D-6). It uses the one
  stack, the one surface and the one history. It adds no empty state, no
  second stack and no merging of two. A pane with its own history is still
  out. By: author.
- **D-22** Widening a bare list opens the default. Why: on the web every page
  starts compact (BR-24), so a wide page load is itself a widening. A rule
  that told the two apart would make the result depend on how the window got
  its size. By: author.

- **D-23** The URL is the list's while the default shows. Why: nothing is
  added to the history, so Back leaves at once, and a resize never changes
  the URL (BR-9). Cost: a link copied then opens the list on a phone. By:
  Nicho, 2026-12-31, chose "/settings". D-29 narrows it: it holds for a list
  that is a page.
- **D-24** What narrowing does, what Back does after another detail, and what
  a link to the default's own path does are options on the default (API-11,
  BR-32 to BR-34). By: Nicho, 2026-12-31, on each of the three: "Shouldn't
  that be controllable?" The values when an app sets nothing are the author's
  picks: they keep the stack, the URL and the history as #4302 has them.

- **D-25** The default detail is approved, with its three options off unless
  set. By: Nicho, 2026-12-31, chose "Approve as written".
- **D-26** A default that locks Back keeps its Escape registration live, so
  Escape does nothing on it, the same as system Back, and the modal around it
  stays open. Why: the lock protects unsaved text, and BR-12 has it cover
  Escape (UC-10). By: the manager, 2026-12-31.

Fragment addresses (#4347).

- **D-27** The page stays in the path and the adaptive screen's own path goes
  in the fragment. By: Nicho, 2026-12-31: "Supporting something like
  myapp.com/chat#settings/profile. The adapative screens have their own paths."
  He had asked for fragments that "indicate the adpative state in the app" and
  "not conflate the query", and that this be flexible.
- **D-28** Every adaptive screen is written that way, and a route can opt out.
  By: Nicho, 2026-12-31, chose "All, unless an app opts out" over the author's
  pick of opting in. Cost, given with the choice: the server renders only the
  list for a shared project link.
- **D-29** A default detail whose list is in the fragment is written there while
  it shows, with an option to turn that off. By: Nicho, 2026-12-31, chose
  "/chat#settings/profile, with an option". The choice said that a default over
  a page stays as in D-23.
- **D-30** `;` joins an anchor to an adaptive path. Why: a second `#` isn't
  valid in a URL and some link parsers reject it, and without a joiner a link
  to a section inside a detail, which works today, would stop working. By:
  author.
- **D-31** A link's `href` is the route's own path. Why: crawlers and pages
  without script need a path the server can answer, and it opens the same
  screen. Cost: a Settings link opened in a new tab comes up over the initial
  screen, as today. By: author.
- **D-32** On the web the page shows alone for the first frame. Why: hydration
  must match what the server sent, and the server can't see the fragment. By:
  author.
- **D-33** The fragment addresses are approved. By: Nicho, 2026-12-31, chose
  "Approve as written". The question named D-30, D-31 and D-32.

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
- The default detail as a real entry the framework pushes and pops: each
  crossing would edit the stack and the browser history, against BR-9, and
  Back would need to know who opened it.
- An app effect that calls `show` when the window is wide: that is the width
  check this feature removes, and it runs a frame late with a history entry.

- The adaptive path written relative to the page (`/projects#/42`): shorter for
  a list and its detail, but Settings over Chat isn't under Chat, so it would
  need a second form. D-27 gives one.
- Named keys in the fragment (`#detail=settings/profile`): longer, and a plain
  anchor would still have to work beside them.
- The page kept in the browser's history data, with the address as today: fixes
  a reload but not a shared link.
- An app-supplied encoding for the fragment: every reader of an address (links,
  native launch, Robot, a remote bundle) would need the app's code before any
  screen exists.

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
- 0.4.0 2026-12-31: draft of the default detail (#4340): BR-25 to BR-31, UC-10
  to UC-14, DB-5, DB-6, API-11 to API-14, T-21 to T-32, WP-7, D-20 to D-22 and
  Q-7 to Q-10. Section 5 gains only the missing close button. Not approved.
- 0.4.1 2026-12-31: the failed T-20 checks rerun on an iPad simulator and an
  Android emulator; all passed. The run found a BR-13 failure (#4342). The
  rules didn't change.
- 0.5.0 2026-12-31: Nicho's answers (D-23, D-24). Narrowing, Back and a link to
  the default are options now: BR-32 to BR-34, T-33 to T-35, and API-11 takes
  a `DefaultDetail`. BR-9 names the two that change the stack on a crossing.
  Still a draft.
- 0.6.0 2026-12-31: the default detail approved by Nicho (D-25). The rules
  didn't change.
- 0.6.1 2026-12-31: #4342 fixed: on Android a menu inside a modal or drawer
  takes Back and Escape first. The rules didn't change.
- 0.6.2 2026-12-31: WP-7 built. D-26: Escape does nothing on a default that
  locks Back.
- 0.7.0 2026-12-31: draft of fragment addresses (#4347): BR-35 to BR-42, UC-15
  to UC-18, DB-7, API-15 to API-19, T-36 to T-43, WP-8 and D-27 to D-32. BR-9,
  BR-26 and D-23 name the exception for a default detail. Not approved.
- 0.8.0 2026-12-31: fragment addresses approved by Nicho (D-33). The rules
  didn't change.
- 0.8.1 2026-12-31: WP-7 reviewed, verdict ready, no rework packages. BR-33
  says where Back goes when the list isn't its stack's first screen, which it
  left open.
- 0.8.2 2026-12-31: WP-8 reviewed, verdict ready apart from the device checks.
  WP-R1 added (#4385): the browser's Back in UC-14. BR-37 says what a link to
  a page alone does over an open adaptive screen, which it left open. API-17
  lists what the seam needed beyond it.
