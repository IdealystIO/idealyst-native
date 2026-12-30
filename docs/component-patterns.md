# Component patterns — signals, refs, memos, and friends

> **Status: review draft.** Written against the 0.3 surface (plain `signal`/
> `memo` fns, inline props, `ReadSignal`/`WriteSignal`). Once reviewed, this
> is intended as the hands-on companion to [ui-layer.md](ui-layer.md) (which
> explains the machinery; this shows the idioms).

Every pattern below follows the house rules: components wear `#[component]`
([idealyst-components](../.claude/skills/idealyst-components/SKILL.md) §9.1), bodies compose with `ui!` (§9.2), children/conditions/loops
live inside the macro (§§9.3–9.4), and signal props declare the narrowest
capability (§9.6a).

---

## 1. The smallest component: local state + reactive text

```rust
use idealyst::{component, signal, ui, Element};

#[component]
pub fn Counter(#[prop(default = 0)] start: i32) -> Element {
    // `start` arrives as Reactive<i32> (reactive-by-default props) — read
    // with .get(). The signal is component-local: the surrounding scope
    // owns it and frees it on unmount.
    let count = signal(start.get());

    ui! {
        view() {
            // Reactive text: `{count}` is live because `count` is a
            // SIGNAL — f-string slots classify by type, like every other
            // reactivity decision. (A bare `text(count.get())` would be a
            // stale snapshot, and is a compile error by design; the
            // closure form `text(move || format!(…))` also works.)
            text { "Count: {count}" }
            button(label = "Increment", on_click = move || count.update(|n| *n += 1))
        }
    }
}
```

Things this demonstrates:

- **Inline props.** The macro generates `CounterProps` from the parameter
  list; `ui! { Counter() }` and `ui! { Counter(start = 5) }` both work, and
  `start = some_signal` passes a *live* value without any change here.
- **Signals are `Copy`.** `count` moves into both closures with no
  `.clone()` ceremony.
- **Reactivity lives at the leaves.** The component fn runs ONCE. Only the
  `text` binding re-renders when `count` changes — there is no re-invocation,
  no VDOM, no diff.

## 2. Derived state: `memo` vs `rx!` vs a plain closure

Three tools, one decision rule — *how expensive is the derivation, and how
many places read it?*

```rust
let items: Signal<Vec<Item>> = signal(Vec::new());

// (a) memo — cached, change-gated, read in several places. Returns
// Memo<usize>: nobody can .set() a derivation.
let total = memo(move || items.get().iter().map(|i| i.price).sum::<usize>());

// (b) rx! — an inline live prop value; no caching, terse.
ui! {
    Tag(label = rx!(format!("{} items", items.get().len())))
}

// (c) a plain closure — reactive text/bindings that are trivial to recompute.
ui! {
    text(move || format!("total: {}", total.get()))
}
```

- `memo` recomputes **once per dependency change** (not per read) and only
  notifies subscribers when the value actually differs (`PartialEq`; use
  `memo_with(eq, f)` for types without it). The body must be pure — a
  `.set()` inside panics.
- Don't cache what's trivial: for a cheap one-off derivation, (b) or (c) is
  lighter than a memo's bookkeeping.

### The snapshot trap — the one rule to internalize

`.get()` subscribes **whoever is currently running** — an effect, a memo, a
`when` condition, a text-binding closure. The component body itself is NOT a
tracked context: it runs exactly once, at build. So a derivation hoisted
into a plain `let` is a **frozen snapshot**, and using it downstream looks
reactive while never updating:

```rust
#[component]
fn NameField(name: Signal<String>) -> Element {
    // ✗ THE TRAP: runs once at build. `too_short` is a plain bool, frozen
    // forever — the branch below will NEVER react to typing.
    let too_short = name.get().len() < 3;

    ui! {
        if too_short {                 // bool → static branch, silently
            text { "Name is too short" }
        }
    }
}
```

The fix is to keep the derivation **behind `move ||`** — then the *type* of
the binding says it's live, and the `if` dispatches reactively because of
that type:

```rust
    // ✓ Memo<bool> — recomputes when `name` changes.
    let too_short = memo(move || name.get().len() < 3);
    // …or inline the read into the condition. Under the 0.4.0 inverted gate,
    // any condition that might read a signal (a `.get()` or any call) is
    // reactive; only a provably signal-free condition stays static:
    //   if name.get().len() < 3 { … }   // reactive
```

One sentence to remember: **a `let` freezes, a closure flows.** Every
fine-grained framework shares this rule (Solid and Leptos are identical) —
it's the price of run-once components, paid back by never diffing.

**The framework catches this trap at edit time:** the `snapshot-condition`
lint rule flags a hoisted `.get()` binding used as a `ui!` `if` condition,
at the `let` where the fix goes. `idealyst dev` runs the linter ambiently
on startup, so this appears without ever invoking `idealyst lint`. Nothing
warns at runtime — the kernel runs a component body untracked by
construction (`component_scope`), so a bare `.get()` there is exactly what
it expects and it has nothing to say about it.

Build-time snapshots are still a legitimate tool when they're *intentional*
(e.g. a structural choice that shouldn't rebuild — IconButton snapshots its
icon-vs-glyph choice this way). Declare the intent with
**`.peek()`** — it reads without subscribing, silences the lint, and tells
every future reader "snapshot, on purpose." Inside a `ui!` condition it is
also the inline escape: `if sig.peek() > 3 { … }` stays a static plain `if`
with borrowed captures. (On a `Reactive<T>` prop the same intent is spelled
`.get_untracked()`; that name does not exist on a signal.) The distinction is
intent: snapshot with `.peek()`, derive with `memo(move || …)`, and treat
a bare `.get()` outside a closure as a smell.

## 3. Conditions and lists — literal Rust, inside `ui!`

```rust
let filter = signal(String::new());
let rows: Signal<Vec<Row>> = signal(load_rows());
let has_rows = memo(move || !rows.get().is_empty());

ui! {
    view() {
        // `if` over a reactive bool (Signal, memo output, or Derived) is a
        // live branch — it swaps subtrees when the condition flips, and the
        // hidden branch's state is DISPOSED (dispose-on-hide).
        if has_rows {
            // Reactive keyed iteration. `key =` is REQUIRED for a reactive
            // collection (compile error without it): rows reconcile by key,
            // so a surviving row keeps its component-local state.
            for row in rows, key = row.id {
                RowView(row = row)
            }
        } else {
            text { "No rows yet" }
        }
    }
}
```

- A plain `bool` condition is static (built once, no reactive machinery) —
  the *type* decides, not a syntax guess.
- `for` over a plain `Vec`/iterator is likewise static; `key =` is accepted
  but unused there.
- State that must survive a branch toggle belongs in the parent scope —
  anything created inside the hidden branch is gone when it hides.

## 4. Refs: imperative handles to rendered primitives

A `Ref<H>` is a `Copy` arena handle the backend fills at mount with a typed
platform-neutral handle (`TextInputHandle`, `ViewHandle`, …).

```rust
use idealyst::{node_ref, text_input, Ref, TextInputHandle};

let query = signal(String::new());
let input_ref: Ref<TextInputHandle> = node_ref!(); // or Ref::new()

// Builder form: constructors return a primitive builder; `.bind(ref)` attaches.
let input = text_input(query, move |v: String| query.set(v))
    .bind(input_ref)
    .placeholder("Search…");

// Later — an event handler, an effect, wherever:
if let Some(h) = input_ref.get() {
    h.focus();
}
// Or without cloning the handle out:
input_ref.with(|h| h.focus());
```

Rules of thumb:

- `get()`/`with()` return `Option` — `None` before mount and after unmount.
- Do **not** call `.set()` on a signal inside a `Ref::with` closure — `with`
  holds the arena borrow and the write aborts ("RefCell already borrowed").
  Read out, close the closure, then write.
- Refs are scope-owned like signals: they die with the component.

### Giving a component a ref — two tiers

**Tier 1 — the forwarded ref (`bind_to` convention).** When the caller
wants the *underlying primitive's* handle (focus it, anchor an overlay to
it), the component exposes a prop and forwards it to its root primitive
(idea-ui's IconButton is the canonical example):

```rust
#[component]
fn IconButton(bind_to: Option<Ref<PressableHandle>>, /* … */) -> Element {
    let mut bound = pressable(children, move || on_click());
    if let Some(r) = bind_to {
        bound = bound.bind(r);   // caller's ref fills at mount
    }
    bound.into_element()
}
```

**Tier 2 — the component's own imperative surface (`#[method]`).** When
the component should expose its *own* API instead of leaking its root
primitive, mark nested fns with `#[method]`: the macro generates a typed
handle struct (fn name + `Handle`) carrying them. No `pub` (the handle
carries the public surface), no `&self` (state comes from the closure
capturing the component body — the attribute is what licenses a "nested
fn" to capture), and `()` returns only: **methods are commands, not
queries** — reads stay signals, so the handle can never become a
subscription-bypassing read side-channel.

```rust
#[component]
pub fn FlowChart() -> Element {
    let nodes: Signal<Vec<Node>> = signal(Vec::new());
    let next_id: Signal<u64> = signal(0);

    /// Append a node with a fresh id.
    #[method]
    fn add_node(label: String) {
        let id = next_id.get();
        next_id.set(id + 1);
        nodes.update(|n| n.push(Node { id, label }));
    }

    ui! {
        view() {
            for node in nodes, key = node.id { text { node.label } }
        }
    }
}
```

Binding uses the **ordinary tag form** — the macro auto-injects a
`bind_to: Option<Ref<FlowChartHandle>>` prop and fills it in-body:

```rust
let chart: Ref<FlowChartHandle> = Ref::new();

ui! {
    view() {
        FlowChart(bind_to = chart)
        button(label = "Add node", on_click = move || {
            if let Some(c) = chart.get() {    // get(), NOT with() — see below
                c.add_node("New step".into());
            }
        })
    }
}
```

So refs attach the same way at both tiers: `bind_to` is *the* prop for
handles — explicit on components forwarding a primitive handle (tier 1),
auto-injected on `#[method]` components (tier 2). (Only the legacy
explicit-props form still returns `Bindable<Handle>` for fn-call
`.bind()` — an injected prop can't be added to an author-written props
struct.)

**Invoking methods: `.get()`, not `.with()`.** `Ref::with` holds the
arena borrow across your closure; a method that writes signals (like
`add_node`) would `.set()` inside that borrow — the "RefCell already
borrowed" abort. `chart.get()` clones the handle out (handles are
`Clone`), releasing the borrow before the call. Rule of thumb:
**`.with()` for reads, `.get()` for method calls that write.**

Both tiers share the `Ref` ground rules from above: `Option` before fill,
non-reactive fill. Note the slot itself lives in the shared substrate's
arena and is not freed on unmount — see
[`reactivity.md` § `Ref<H>`](./reactivity.md#refh--the-imperative-handle-slot).

### Attaching refs per DSL

`.bind(r)` lives on the primitive builders (fn-call form); `jsx!` sugars
it as a `ref={r}` attribute. `ui!` has no `ref =` prop — inside `ui!`,
attach refs through a component's `bind_to` prop, or build that one child
in fn-call form.

## 5. Props: the capability ladder

Reactive-by-default wrapping means a plain data param accepts a literal, a
signal, or an `rx!` computation. For *signal-typed* props, declare the
narrowest half that's honest (§9.6a):

```rust
#[component]
pub fn ItemList(
    /// Observe-only: the signature PROVES this component never mutates
    /// the caller's list. Pass `items = list.read_only()`
    /// for a signal or memo.
    items: ReadSignal<Vec<Item>>,

    /// Report-up only: this child can push a selection out but cannot
    /// read it back (so it can't accidentally subscribe itself).
    selection_out: WriteSignal<Option<ItemId>>,

    /// Plain data — arrives Reactive<String>, callers may pass any of
    /// "static str" / a Signal / rx!(…).
    title: String,

    /// Genuinely two-way state keeps the unified handle — the component
    /// both reads and writes it (the controlled-input pattern).
    query: Signal<String>,

    /// Report-up as an event: the caller binds `on_activate`. Unset
    /// when it doesn't, so there is no `Option`.
    activate: Event<ItemId>,

    /// Receives the call site's `{ … }` children block
    /// (`Children` is `Vec<Element>`).
    children: Children,
) -> Element {
    // …
}
```

Container components that receive children just splat them:

```rust
ui! {
    view() {
        text(move || title.get())
        children          // bare-identifier child splat
    }
}
```

### Events: data going up

Props carry data down. An `Event<T>` sends it up: the component declares
a typed output and emits it, and the caller binds a handler.

```rust
#[component]
pub fn Checkbox(
    checked: bool,
    change: Event<bool>,                              // bound as on_change
    #[prop(args(x, y))] dragged: Event<(f32, f32)>,   // bound as on_dragged
    remove: Event<()>,
    #[prop(required)] submit: Event<CheckForm>,       // a call without on_submit doesn't compile
) -> Element {
    ui! {
        pressable(on_click = move || change.emit(!checked.get())) { … }
        if remove.is_set() {
            button(label = "Remove", on_click = remove)
        }
    }
}
```

- **One payload.** `Event<()>` carries nothing (`remove.emit(())`) and
  several values travel as a tuple (`dragged.emit((x, y))`). `args(x, y)`
  names the payload for tools and changes no type.
- **The caller writes `on_<name>`.** The macro names the prop `on_change`
  and the body keeps `change`. A parameter that already starts with `on_`
  keeps its name: use that when the short one is taken (`open: bool` with
  `on_open: Event<()>`) or is a keyword (`on_move`). In an explicit
  `#[props]` struct, write the field as the caller binds it
  (`pub on_change: Event<bool>`).
- **Unset by default, never an `Option`.** Emitting an event nobody bound
  does nothing. Draw a control that exists only for an event under
  `if remove.is_set()`.
- **Nothing comes back.** What the caller did with it (pending, failed,
  done) returns as props, below. A callback that must answer (a filter, a
  label, a key handler) stays an `Rc<dyn Fn(…) -> R>` prop.
- **The direct caller only.** To pass an event further up, declare your
  own and give it to the child: `Checkbox(on_change = change)`.
- **A `Copy` handle**, like a `Reactive` prop: use it in as many closures
  as you like, without `.clone()`. It belongs to the scope that bound it,
  and emitting after that scope is gone panics with
  `idealyst[stale-signal-handle]`.

What a caller can bind:

| `on_dragged = …` | |
|---|---|
| `move \|x, y\| …` | a tuple's fields, one by one |
| `move \|(x, y)\| …`, `move \|p\| …` | the payload whole |
| `move \|\| …` | ignores the payload |
| `cb` | an `Rc<dyn Fn(f32, f32)>`, or an `Option` of one |
| `dragged` | the component's own event of the same type |
| `handler!(…)` | a handler written as data, below |

An event also fills a callback prop (`Rc<dyn Fn(T)>` or an `Option` of
one) and a primitive's handler, and a callback prop fills a primitive's
handler, so components with either kind of prop compose. An unset event or
a `None` leaves the primitive's optional handler (`on_hover`, `on_scroll`)
unattached. A primitive's handler that
borrows its payload (`on_touch`) or answers (`on_key_down`) takes a
closure only.

**Handlers as data.** A handler that only passes something on can be
written with `handler!`, in the forms a declarative component uses:

| `on_… = handler!(…)` | |
|---|---|
| `remove` | passes the payload on to an event or callback |
| `change(checked.not())` | emits with a mapped payload |
| `rename(id, payload)`, `payload.0`, `payload.name` | uses the incoming payload, whole or one field |
| `save(form_id)`, `action::toast::show("Saved")` | calls a function that returns nothing |
| `navigate("settings")` | calls the `navigate` in scope with a route id |
| `open_url(url)` | opens a URL outside the app |
| `[save(form_id), close]` | runs each in order |

An argument is the payload or a value, never a mix of the two. A value is
coerced as a component prop is and read when the event fires, so pass a
prop or signal itself (`checked.not()`, `id`) with no `.get()`. It belongs
to the component that wrote the handler. A name that takes the whole
payload is written alone; write `close()` to call something and drop the
payload. Anything that decides or computes from the payload is a function
to call, or a closure. `open.toggle()` and `query.set(payload)` are
reserved for declarative signals and refused for now.

Inside `ui!` and `jsx!`, only a bare `handler!` or the framework's own path
(`runtime_core::handler!`) is read as this one. An app's macro of the same
name is written there with its path (`my::handler!`) and is an ordinary
expression.

In a `#[component(declarative)]` body the same forms are written without
`handler!`, for `Event` props and callback props alike:

```rust
#[component(declarative)]
pub fn Row(id: String, checked: bool, change: Event<bool>, remove: Event<()>) -> Element {
    ui! {
        view {
            toggle(value = checked, on_change = change)
            pressable(on_click = change(checked.not()))
            if remove.is_set() { pressable(on_click = [actions::archive(id), remove]) }
        }
    }
}
```

A function such a handler calls is marked, so a design tool can list it
and check what it's given:

```rust
/// Move the row to the archive.
#[declarative_fn]
pub fn archive(id: String) { … }

#[declarative_fn(name = "toast.show")]   // an action, called by this name in a design
pub fn show(message: String) { … }
```

It takes owned values, is neither `async` nor generic, and returns
nothing: what the work came to goes back into state the function writes,
or down as props. A call to an unmarked function is a compile error
(`function_not_declarative`). `navigate` and `open_url` need no mark. In
the catalog's `declarative` verdict, `idealyst catalog` follows the file's
`use` items to the function a call names; a catalog read from the running
build has no imports, and says `function_unresolved` (unknown) for a call
that isn't the full path of a marked function or one in the same module. The
closure `move || archive(id)` reads as the same call, and any other
closure keeps the component from being declarative.

A declarative component takes per-instance `styles` and an optional
`test_id` as parameters:

```rust
#[component(declarative)]
pub fn Pill(
    label: String,
    #[prop(default = PillTone::Calm)] tone: PillTone,
    #[prop(static)] styles: PillSlotStyles,
    #[prop(static)] test_id: Option<&'static str>,
) -> Element {
    ui! {
        view(style = PillStyles::root().set(tone).overridden(styles.root.as_ref()), test_id = test_id) {
            text(style = PillStyles::label().overridden(styles.label.as_ref())) { label }
        }
    }
}
```

Callers see the props `#[props(styles = PillStyles)]` would give them.
Once `styles` is declared, every binding of one of the component's own
slots applies that slot's override, and `styles` has no other use in the
body; a binding that misses it is a compile error (`sheet_not_data`).
Passing `styles = …` to another component from a declarative body isn't
supported yet.

**Emit, busy, result.** When the parent does async work with an event, the
outcome comes back down as props. `mutation` holds it:

```rust
let save = mutation(|form: SignupForm| async move { api::sign_up(form).await })
    .concurrency(Concurrency::IgnoreWhileBusy);
let (run, busy, failed) = (save.clone(), save.clone(), save);
ui! {
    SignupForm(
        on_submit = move |form| run.trigger(form),
        busy = rx!(busy.loading()),
        error = rx!(failed.error().map(|e| e.to_string())),
    )
}
```

`resource` fits a load that follows its inputs, and `async_reducer` an
action that also folds its result into a store.

### Slots: UI passed in

A slot is UI the caller hands to a component. `Slot<T>` is a builder the
component places where it wants, on demand and as often as it wants,
giving it a `T`. `Children` is the default slot.

```rust
use idealyst::slot::Slot;

#[component]
pub fn ContactList(
    contacts: Vec<Contact>,
    header: Slot,                                         // no data
    #[prop(required, args(contact))] row: Slot<Contact>,  // receives one contact
    children: Children,
) -> Element {
    ui! {
        view {
            if header.is_set() { header }
            for contact in contacts, key = contact.id { row.build(contact) }
            children
        }
    }
}

ui! {
    ContactList(contacts = contacts) {
        slot header { Heading(content = "Team") }
        slot row(contact) { text { contact.name } }
        text { "Everything else is children." }
    }
}
```

- **Placing one.** A `Slot` (no data) is placed by naming it: `header`.
  One with data is built with it: `row.build(contact)`. An unset slot
  draws nothing, and `is_set()` says whether the caller filled it, for
  structure that exists only then. `#[prop(required)]` makes an unfilled
  slot a compile error, and `args(name)` names the data for tools.
- **Several values are a tuple** (`Slot<(usize, Contact)>`), bound field by
  field (`slot cell(index, contact)`) or whole (`slot cell(pair)`). A block
  that binds nothing ignores the data.
- **The fill sits directly in the component's block**, once per name. Put a
  condition or loop inside it. The rest of the block is `children`, and a
  block of fills only sets none. `slot` is special only when a name follows
  it, so a value or function called `slot` parses as before.
- **A `Copy` handle**, like `Event`: it forwards to a child as it is
  (`Card(header = header)`). What a fill creates when it is built belongs
  to the scope that builds it, so a row's state goes with the row.
- **The older slot props take the same syntax**: `Element`,
  `Option<Element>`, `Rc<dyn Fn() -> Element>` (and `Option` of one, and
  `Rc<dyn Fn(T) -> Element>` with data), and builder types with
  `From<closure>` such as idea-ui-layout's `Slot` and `OptionalSlot`.
  Writing them as props (`leading = ui! { … }`, `body = move || ui! { … }`)
  keeps working, and a closure also fills a `Slot`.
- **A fill is a `move` closure**, whatever the prop's type, so it takes the
  values it names (an `Element` prop's fill runs at once). Signals and
  events are `Copy`; clone a `String` the call also needs elsewhere.
- `jsx!` fills slots as props (`header={move || jsx! { … }}`).
- **The name.** `Slot` by itself is still the deprecated region trait
  (§8), so import `idealyst::slot::Slot` until the next major. A prop
  typed `Slot` or `Children` is never wrapped in `Reactive`; a data type of
  your own with one of those names needs `#[prop(reactive)]` for that.

### The handler paradigm

On **primitives**, handlers are plain `move` closures — as props in `ui!`
(`on_click = move || …`, `on_change = move |v: String| …`) or chained on
the builder form (`.on_key_down(move |e: &KeyEvent| …)`, `.on_hover`,
`.on_touch`). `Copy` signal handles make capture ceremony-free.

On **components**, a handler is what binds an event. Older components
take `Handler` props instead (`Handler<dyn Fn(Args)>` with arguments;
`Handler` is an alias of `Rc<dyn Fn(…)>`); both are called the same way
from `ui!`, where a closure written inline is made with `handle`. An app
that names one makes it with `handle(move || …)`, which lets the handler create state
its component then owns (see `reactivity.md`, "What `handle` does").
For `Handler` props, three rules:

1. Required handlers are bare `Handler`; optional ones are
   `Option<Handler>`, bound **only when present** (§9.6) — never a
   silent no-op default, which blocks hit-test fall-through on some
   backends.
2. The props machinery deliberately leaves handler types **unwrapped**
   (the `#[props]`/inline-props skip-list): a `Reactive<Rc<dyn Fn>>` is
   meaningless — handlers are capabilities, not data.
3. Forwarding is a move-clone into the primitive's closure:
   `pressable(children, move || (on_click)())`.

Handler *bodies* run outside any tracked context: a `.get()` there is a
one-shot imperative read (correct — no snapshot warning), writes are
born-batched (several `set()`s in one handler coalesce into one
fan-out), and a handler firing late — after its component unmounted — is
a safe generational no-op, so fire-and-forget async completions are
fine.

## 6. Effects, cleanup, and reactivity outside the tree

```rust
// INSIDE a component: scope-owned, no handle to manage. The block is the
// reactive unit — dependencies are tracked automatically, `move` implied.
effect!({
    let q = query.get();
    log::info!("query is now {q}");
});

// Teardown pairs with the effect: fires before every re-run AND on disposal.
effect!({
    let stream = subscribe(topic.get());
    on_cleanup(move || stream.close());
});

// OUTSIDE the tree (app init, async callback, service): `watch` returns a
// Subscription whose lifetime YOU own — store it or `.leak()`.
let _sub = watch(move || {
    persist_setting(theme.get());
});
```

The split matters: `effect!` creates into the ambient world and the
enclosing ownership scope frees it; `watch` puts the effect in a private
scope and hands you the handle. Effect creation needs `World::enter`, so
`effect!` belongs in a component body, another effect, or any
world-entered build scope — not in an event handler
(`crates/runtime/world/src/lib.rs`). `watch` has the same requirement.

Note the cleanup shape: `on_cleanup` is legal only inside a **running
effect**, so the paired teardown above works because it sits in the
effect body. `on_cleanup` directly in a component body panics.

Two write-side idioms worth knowing:

- **Every turn is one batch.** A `set()` stages; the driver's flush commits
  every write made during the handler as one logical update, so several
  `set()`s in one handler produce one fan-out. There is no `batch(…)` to
  call — see [`automatic-batching.md`](./automatic-batching.md).
- **Read-modify-write uses `update`.** Reads never see a staged value, so
  `set(count.get() + 1)` twice in one handler nets `+1`;
  `count.update(|n| n + 1)` composes on the staged value and nets `+2`.
- A write after the owning **world** is gone (a late async callback on an
  unmounted app) is a **safe no-op**, not a crash. A write through a stale
  handle in a live world still panics — that's a real use-after-unmount.

## 7. Context: dependency injection down the scope tree

```rust
#[derive(Clone)]
struct Theme { accent: Color }

// In an ancestor:
provide(Theme { accent: color::parse("#7c3aed").unwrap() });

// In any descendant (keyed by TYPE — newtype to disambiguate duplicates):
let theme = inject::<Theme>();
```

A provision is **owned by the scope that made it**: a `when`/`switch`
branch that re-provides shadows its parent, and the shadow is retracted
when the branch disposes, re-exposing the parent's value. That ownership
is what keeps a context value from outliving scope-owned handles it
carries — an entry holding a freed `Signal` would abort on the next
reader's first `get()`.

When scope ownership isn't the lifetime you want: `unscope(|| provide(v))`
pins a world-lifetime service (a theme or i18n context created lazily on
first use), and wrapping the `provide` in its own `collect_owned` bounds
it to a region — for code with no ambient scope of its own to belong to.

Context follows the tree: `inject` returns the innermost live provision
around the reader, and a provision reaches only what its provider builds —
not a sibling built after it. An event handler runs outside the tree, where
`inject` returns the newest live provision of the type: inject in the body
and move the value into the handler.

## 8. Regions: filling a place an ancestor owns

Sometimes a component needs to contribute UI to a place it doesn't
render — a page adding buttons to the app shell's header, a screen adding
breadcrumbs to a toolbar. Reach for a region only when props genuinely
can't get there.

**First check whether a prop works.** If the region's owner is at the call
site, pass the content directly. `Alert`'s `action` takes an `Option<Element>`;
`Autocomplete`'s `header`/`footer` take builders that receive live state.
Direct, no shared key, no constraint on how many hosts exist. Most
problems of this shape are this one. ("Slot" means exactly that: UI
passed *into* a component.)

Regions are for when the owner is several levels up and the components in
between know nothing about the content:

```rust
use idealyst::{fill_region, region_outlet, Region};

// A region is identified by a marker TYPE — same disambiguation rule as
// `provide`/`inject`. Two crates can both ship `HeaderActions`.
pub struct HeaderActions;
impl Region for HeaderActions {}

// The owner renders the outlet.
#[component]
fn AppShell(children: Vec<Element>) -> Element {
    ui! {
        view(style = shell) {
            view(style = header) {
                Typography(content = "My App".to_string())
                region_outlet::<HeaderActions>()
            }
            view(style = body) { children }
        }
    }
}

// Any descendant fills it, from its body. Withdrawn on unmount.
#[component]
fn SettingsPage() -> Element {
    let dirty = signal(false);
    fill_region::<HeaderActions>(move || ui! {
        Button(label = "Save", disabled = !dirty.get(), on_click = save)
    });
    ui! { view() { /* …page body… */ } }
}
```

This is not a portal. A `portal` escapes to the *host root* through a
backend window-level mount; a region renders inside the ordinary layout
tree, wherever the outlet sits, and is pure scene composition — a signal,
a context entry, and a keyed list. It lives in the framework rather than a
component library because a region is an **interop protocol**: a page built
on one component library has to be able to fill a region rendered by
another, which a library-local copy could never do.

**Store builders, never elements.** A fill holds `Rc<dyn Fn() -> Element>`.
An `Element` is a single-use blueprint that `realize` consumes; it isn't
`Clone` and can't be parked in a signal and re-rendered. Because the fill
is a closure, reactivity works normally — capture the filler's signals and
the content re-renders on its own. Conditional content goes *inside* the
builder (`ui!`'s `if`), not around the `fill_region` call, which runs once.

**The lifetime rule.** Content is realized in the *outlet's* scope while
the builder captures the *filler's* signals — and the filler is usually
the shorter-lived of the two. `fill_region` anchors withdrawal with
`on_scope_drop` (§6), so the entry leaves in the same flush that tears the
filler down. That's why filling is a call in a component *body*: the
body's scope is the lifetime being tracked. A fill left behind by a dead
filler would abort on its next rebuild with `stale-signal-handle`.

**One outlet per region type.** The feed is world-lifetime, created lazily by
whichever side touches the region first. That's what makes publish and
render order-independent — necessary, because a `ui!` children block
builds bottom-up, so `SettingsPage`'s body runs *before* `AppShell`'s and
a scope-owned feed would find no provider. The cost is that a second
outlet renders the same content (and logs a warning). Two regions that
need different content are two region types, one line each.

A fill is a staged write, so content lands on the next flush — including
the first mount. The boot path flushes before the first paint, so there's
no visible frame with an empty region.

`region_is_filled::<S>()` is a tracked read, for chrome that should collapse
when nothing is published:

```rust
ui! {
    view() {
        if region_is_filled::<HeaderActions>() {
            view(style = header_bar) { region_outlet::<HeaderActions>() }
        }
    }
}
```

Multiple components may fill one region; all render, ordered by
`fill_region_at::<S>(order, …)` with publish order breaking ties.

**Renamed from slots.** These were `Slot`, `fill_slot`, `fill_slot_at`,
`slot_outlet` and `slot_is_filled`. The old names still compile, including
`impl Slot for Marker {}`, with a deprecation warning naming the new one,
and share the same feed. They go at the next major.

## 9. A worked example: search-filtered list

Everything above, composed — the shape most real components take:

```rust
use std::rc::Rc;
use idealyst::{component, effect, memo, signal, ui, Element, ReadSignal, Signal};

#[component]
pub fn ContactPicker(
    /// Observe-only source of truth, owned by the caller.
    contacts: ReadSignal<Vec<Contact>>,
    /// Fires with the chosen id. Optional per §9.6.
    on_pick: Option<Rc<dyn Fn(ContactId)>>,
) -> Element {
    // Local UI state.
    let query = signal(String::new());

    // Derived, cached, read-only: recomputes only when the query or the
    // source list changes; notifies only when the RESULT differs.
    let visible: ReadSignal<Vec<Contact>> = memo(move || {
        let q = query.get().to_lowercase();
        contacts.get().into_iter()
            .filter(|c| c.name.to_lowercase().contains(&q))
            .collect()
    }).read_only();
    let none_match = memo(move || visible.get().is_empty());

    ui! {
        view() {
            text_input(
                value = query,
                on_change = move |v: String| query.set(v),
                placeholder = "Search contacts…",
            )

            if none_match {
                text { "No matches" }
            } else {
                for contact in visible, key = contact.id {
                    // Conditional binding, not a silent no-op closure.
                    ContactRow(
                        name = contact.name,
                        on_press = on_pick.clone().map(|cb| {
                            let id = contact.id;
                            Rc::new(move || cb(id)) as Rc<dyn Fn()>
                        }),
                    )
                }
            }
        }
    }
}
```

What to notice, reading top to bottom: the caller keeps ownership of the
data (`ReadSignal` prop — this component provably can't mutate it); the
query is genuinely local so it's a local `signal`; the filtered view is a
`memo` because it's read by both the emptiness check and the loop; the
branch and the keyed loop are literal Rust inside `ui!`; and rows reconcile
by `contact.id`, so typing in the search box never tears down a row that
survives the filter.

## Anti-patterns (the linter catches most of these)

| Don't | Do | Why |
| --- | --- | --- |
| `signal!(0)` / `memo!(e)` | `signal(0)` / `memo(move || e)` | the macros are removed (0.3) |
| `Signal::new(0)` | `signal(0)` | redundant spelling (`prefer-signal-fn`) |
| `text(count.get())` | `text(move || count.get())` | bare read is a stale snapshot — compile error by design |
| `let ok = x.get()… ;` then `if ok { … }` in `ui!` | `let ok = memo(move || x.get()…)` or inline the `.get()` in the condition | hoisted snapshot — the branch silently never updates (see "The snapshot trap") |
| keyless `for x in sig { … }` | `for x in sig, key = x.id { … }` | reactive lists must reconcile — compile error by design |
| `for x in sig.get() { … }` in `ui!` | `for x in sig, key = x.id { … }` | `.get()` in the header freezes a build-time snapshot — the list renders once and never updates (`snapshot-loop`; see the `keyed_list_add_remove` recipe) |
| building children in a `Vec::push` loop outside `ui!`, or `.map(\|x\| ui!{…}).collect()` | write them inside `ui!` with `for … , key = …` (§9.3) | defeats keyed reconciliation + reactive-scope inference (`prefer-keyed-list`) |
| `signal()` / `memo()` in a plain handler (`on_select = move \|\| options.set(vec![signal(…)])`) | make it with `handle(move \|\| …)`, which gives the component ownership of what it creates | a plain handler runs after the build with nothing to own what it creates — panics (`create-in-handler`) |
| `Reactive::from(…)` / `derive(…)` in a plain handler; any creation in a timer or task callback (`after_ms`, `spawn_then`) | `rx!(…)`, a `LiveValue` or the plain value for a `Reactive`; create state in the component body and set it from the callback | a `Reactive` is a slot the world holds, as a signal is, and a callback runs outside every build even when a `handle` started it — panics (`create-in-handler`) |
| `effect()` / `watch` / `inject()` in any handler, `handle` included | create effects in the component body; `inject` there and move the value in | each event would start another reaction that runs until unmount; a handler has no context (`create-in-handler`) |
| `.set()` inside a memo body | derive from inputs | memos are pure — panics |
| `.set()` inside `Ref::with` | read out, then set | `with` holds the arena borrow — aborts |
| a no-op default closure for an optional callback | `Option<Handler>` + bind-when-present (§9.6) | silent handlers block hit-test fall-through |
| `Signal<T>` prop on an observe-only component | `ReadSignal<T>` (§9.6a) | the signature should prove what the component can do |
