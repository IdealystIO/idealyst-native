//! Hand-curated registration table for [`UtilityEntry`].
//!
//! Same lock pattern as `primitives.rs`: `UtilityEntry` carries a
//! private `_seal: ()` so only this crate can construct one. Third
//! parties wanting to expose chat-callable helpers should use
//! `#[idealyst_tool]` (open by design) rather than reaching for this
//! slice.

use crate::{ParamSpec, UtilityCategory, UtilityEntry};

inventory::submit! {
    UtilityEntry {
        name: "signal",
        module_path: "idealyst",
        docs: "Create a reactive `Signal<T>` from an initial value — the unit of mutable state in a component. A plain function (the historical `signal!` macro was removed; drop the `!`). `T` is inferred. Read with `.get()` (subscribes the surrounding reactive scope). Write surface: `.set(v)` is equality-guarded (`T: PartialEq` — a same-value write wakes no subscribers); `.set_always(v)` writes and always notifies (for deliberate same-value retriggers — NOT an escape from the `PartialEq` bound, which is on the whole handle: a type with no `PartialEq` cannot be stored in a signal at all; give it a pointer-identity impl, or wrap it in `idealyst::ByIdentity<T>` / `ByIdentityArc<T>` when it is not yours to change); `.touch()` notifies without writing; `.set_untracked(v)` writes without notifying; `.update(|v| …)` mutates in place and always notifies. Equivalent to `Signal::new(value)`; the fn form is canonical. Capability halves: `.split()` → `(ReadSignal, WriteSignal)`, `.read_only()`, `.write_only()` — same slot, but the type only permits reading / writing. Type a prop `ReadSignal<T>` when the component observes without mutating. See [[reactivity]].",
        params: &[
            ParamSpec {
                name: "value",
                type_str: "T",
                type_short_name: "T",
            },
        ],
        return_type: "Signal<T>",
        return_type_short: "Signal",
        category: UtilityCategory::Reactive,
        snippet: "let ${1:name} = signal(${2:value});",
        _seal: (),
    }
}

inventory::submit! {
    UtilityEntry {
        name: "spawn_then",
        module_path: "idealyst",
        docs: "Bridge async APIs into synchronous UI code: `spawn_then(future, |result| { … })` runs `future` detached, then applies `result` in the callback. THE way to call an `async` SDK/server fn from a handler or component body (crate feature `async-driver`; generated wrappers enable it). Put ALL signal reads and writes in the CALLBACK, never in the future. Why: every `.await` is a flush boundary — the host flushes after each future poll, so the world commits, structural drivers run, and scopes are torn down BETWEEN two adjacent lines of one async block. A `Signal<T>` is `Copy` and captures into an `async move` with nothing in the types objecting, so a write after the await lands on a freed slot and aborts the app with `idealyst[stale-signal-handle]` (the classic case: a save handler that navigates on success — the navigation drops the screen and the trailing `busy.set(false)` dies every time). The callback is `FnOnce`, not a future, so it cannot suspend: it runs inside one turn with the liveness check immediately before it, making the update ATOMIC — every write lands or none does, which no per-write `is_alive()` guard can promise. Reads are covered too, and that matters more: a stale READ can never be made benign (there is no value to synthesize). The in-flight IO still completes; only its result is discarded, so a save is never abandoned mid-write. For declarative async state prefer `resource(deps, fetcher)` (fetch-and-store) or `mutation(handler)` (submit-and-settle), which carry the same guard. `idealyst::driver::spawn_detached` remains for genuinely detached work that must OUTLIVE the component (a background upload, a storage write-through). Anchoring: a call from a component body or effect binds to that scope; a call from an event handler binds to the node that mounted the handler — so if the handler's own write rebuilds that control (a `busy` flag driving its `loading`), use `spawn_then_in` with the component's `ScopeAlive`. The `signal-across-await` lint flags the raw form. See [[reactivity-in-depth]].",
        params: &[
            ParamSpec {
                name: "task",
                type_str: "impl Future<Output = T>",
                type_short_name: "Future",
            },
            ParamSpec {
                name: "then",
                type_str: "impl FnOnce(T)",
                type_short_name: "FnOnce",
            },
        ],
        return_type: "()",
        return_type_short: "()",
        category: UtilityCategory::Reactive,
        snippet: "spawn_then(\n\tasync move { ${1:task}.await },\n\tmove |${2:result}| {\n\t\t$0\n\t},\n);",
        _seal: (),
    }
}

inventory::submit! {
    UtilityEntry {
        name: "spawn_scoped",
        module_path: "idealyst",
        docs: "Run a future for as long as its scope lives: `let task = spawn_scoped(async move { … })` returns a `ScopedTask` (`task.abort()` stops it early, `task.is_stopped()` reports whether it has stopped). The future is dropped when the scope tears down, and when an effect that spawned it re-runs. Unlike `spawn_then`, the future may write signals after an `.await`. Use it for a loop or a poll; load data a screen shows with `resource`. See [[reactivity-in-depth]].",
        params: &[
            ParamSpec {
                name: "task",
                type_str: "impl Future<Output = T>",
                type_short_name: "Future",
            },
        ],
        return_type: "ScopedTask",
        return_type_short: "ScopedTask",
        category: UtilityCategory::Reactive,
        snippet: "let ${1:task} = spawn_scoped(async move {\n\t$0\n});",
        _seal: (),
    }
}

inventory::submit! {
    UtilityEntry {
        name: "spawn_then_in",
        module_path: "idealyst",
        docs: "`spawn_then` with an explicit lifetime: `spawn_then_in(&alive, future, |result| { … })` applies `result` only while `alive`'s scope is up, instead of the scope ambient at the call. Needed in exactly one common place — an event handler whose own write rebuilds the control it is mounted on (`busy.set(true)` with `busy` driving the button's `loading` / `disabled`, or an `if` around it). There plain `spawn_then` binds to that control, the rebuild flips its token, and the result is silently dropped (spinner forever). Take `let alive = ScopeAlive::current();` in the COMPONENT BODY and pass it here: the task survives the control's rebuild and still dies when the component unmounts. idea-ui's `Button` already re-anchors its `on_click`. A press that closes its own dialog, menu or popover needs neither: idea-ui's overlays call `mark_overlay`, so the reply runs while whatever opened the overlay stays mounted. The `spawn-then-handler-anchor` lint flags the unanchored shape. See [[reactivity-in-depth]].",
        params: &[
            ParamSpec {
                name: "alive",
                type_str: "&ScopeAlive",
                type_short_name: "ScopeAlive",
            },
            ParamSpec {
                name: "task",
                type_str: "impl Future<Output = T>",
                type_short_name: "Future",
            },
            ParamSpec {
                name: "then",
                type_str: "impl FnOnce(T)",
                type_short_name: "FnOnce",
            },
        ],
        return_type: "()",
        return_type_short: "()",
        category: UtilityCategory::Reactive,
        snippet: "spawn_then_in(\n\t&${1:alive},\n\tasync move { ${2:task}.await },\n\tmove |${3:result}| {\n\t\t$0\n\t},\n);",
        _seal: (),
    }
}

inventory::submit! {
    UtilityEntry {
        name: "memo",
        module_path: "idealyst",
        docs: "Cached derived signal: `memo(move || expr)` recomputes when a signal the closure reads changes, and notifies subscribers only when the value actually differs (`T: PartialEq`). A plain function (the historical `memo!` macro was removed — write the `move ||` yourself). Returns the READ half only (`ReadSignal<T>`): a memo is a pure derivation, so its output is not writable. Use for derived state read in several places or expensive to compute — the work runs once per dependency change, not once per read. For a cheap derivation, a plain closure or `rx!` is lighter; for a near-equality comparison (float tolerance) call `memo_with(eq, f)` — it narrows the comparison but does not lift the bound, so a type with no equality at all still needs a `PartialEq` impl or a `idealyst::ByIdentity<T>` wrapper. Body must be pure — a `.set()` inside the compute panics. See [[reactivity]].",
        params: &[
            ParamSpec {
                name: "f",
                type_str: "impl Fn() -> T",
                type_short_name: "Fn",
            },
        ],
        return_type: "ReadSignal<T>",
        return_type_short: "ReadSignal",
        category: UtilityCategory::Reactive,
        snippet: "let ${1:name} = memo(move || ${2:expr});",
        _seal: (),
    }
}

inventory::submit! {
    UtilityEntry {
        name: "platform",
        module_path: "idealyst",
        docs: "Returns the current runtime platform (`Ios`, `Android`, `Web`, `MacOs`). Use to branch on backend for legitimate platform variance (different keyboard shortcuts, different copy). Do NOT use this to paper over rendering differences — a primitive that looks different on one backend is a bug in that backend.",
        params: &[],
        return_type: "Platform",
        return_type_short: "Platform",
        category: UtilityCategory::Platform,
        snippet: "",
        _seal: (),
    }
}

inventory::submit! {
    UtilityEntry {
        name: "open_url",
        module_path: "idealyst",
        docs: "Open an external URL in the host's default handler — a new browser tab on web, Safari/Mail via `UIApplication.open` on iOS, an `ACTION_VIEW` intent on Android, the default browser via `NSWorkspace` on macOS. For *leaving* the app (external pages, `mailto:`, `tel:`); in-app navigation must use the `link` primitive so web stays single-page. Fire-and-forget — a logged no-op on backends with no opener (terminal, CPU, runtime-server). To leave the app in its own tab instead (a hosted checkout that returns to the app), use `open_url_in_place`.",
        params: &[
            ParamSpec {
                name: "url",
                type_str: "& str",
                type_short_name: "str",
            },
        ],
        return_type: "()",
        return_type_short: "()",
        category: UtilityCategory::Platform,
        snippet: "open_url(${1:url});",
        _seal: (),
    }
}

inventory::submit! {
    UtilityEntry {
        name: "open_url_in_place",
        module_path: "idealyst",
        docs: "Open an external URL in place of the app: on web the app's own tab navigates to it (`location.assign`), so a hosted checkout, billing portal or sign-in page returns the person to the app in the same tab instead of leaving two copies open. The app unloads; carry what it needs in the return URL or storage. On every native backend it is exactly `open_url` (the system browser or handler; the hosted page comes back through a deep link). A logged no-op where `open_url` is (terminal, CPU, runtime-server).",
        params: &[
            ParamSpec {
                name: "url",
                type_str: "& str",
                type_short_name: "str",
            },
        ],
        return_type: "()",
        return_type_short: "()",
        category: UtilityCategory::Platform,
        snippet: "open_url_in_place(${1:url});",
        _seal: (),
    }
}

inventory::submit! {
    UtilityEntry {
        name: "parse",
        module_path: "idealyst::color",
        docs: "Parse a CSS-ish color string (`#abc`, `#aabbcc`, `#aabbccdd`, `rgb(r,g,b)`, `rgba(r,g,b,a)`, named colors) into the canonical `Rgba` byte intermediate. Centralized in runtime-core; backends use 1-line shims. See `parse_or` for an infallible variant with a fallback.",
        params: &[
            ParamSpec {
                name: "input",
                type_str: "& str",
                type_short_name: "str",
            },
        ],
        return_type: "Result<Rgba, ColorParseError>",
        return_type_short: "Rgba",
        category: UtilityCategory::Color,
        snippet: "parse(${1:input})",
        _seal: (),
    }
}

inventory::submit! {
    UtilityEntry {
        name: "now_micros",
        module_path: "idealyst::time",
        docs: "Current time in microseconds since the platform's monotonic reference. Wraps the active backend's clock (web: `performance.now()`, native: `mach_absolute_time` / `clock_gettime`). The backend MUST install a time source via `install_time_source(...)` before this returns non-zero on wasm32.",
        params: &[],
        return_type: "u64",
        return_type_short: "u64",
        category: UtilityCategory::Time,
        snippet: "",
        _seal: (),
    }
}

inventory::submit! {
    UtilityEntry {
        name: "color_scheme",
        module_path: "idealyst",
        docs: "Returns the platform's light/dark preference (`Auto`, `Light`, `Dark`): read at mount, then updated when the OS switches. A plain read — use `system_color_scheme()` (a signal) to re-run on a change. Install a matching theme at startup to avoid a flash; `Tokens::follow_system` and idea-theme's `ColorScheme::Auto` follow the OS on their own. The framework-level accessor; theme objects themselves live in the `idea-theme` SDK, not here.",
        params: &[],
        return_type: "ColorScheme",
        return_type_short: "ColorScheme",
        category: UtilityCategory::Platform,
        snippet: "",
        _seal: (),
    }
}

inventory::submit! {
    UtilityEntry {
        name: "system_color_scheme",
        module_path: "idealyst",
        docs: "The platform's light/dark preference as a `ReadSignal<ColorScheme>`, followed live (macOS sunset schedule, iOS Control Centre, Android dark theme, a browser following the OS). Read it in an effect to keep app-local colours in step with the OS; a theme installed with `Tokens::follow_system` or idea-theme's `ColorScheme::Auto` already follows it.",
        params: &[],
        return_type: "ReadSignal<ColorScheme>",
        return_type_short: "ReadSignal<ColorScheme>",
        category: UtilityCategory::Platform,
        snippet: "",
        _seal: (),
    }
}

inventory::submit! {
    UtilityEntry {
        name: "safe_area_insets",
        module_path: "idealyst",
        docs: "Current platform safe-area insets (top, right, bottom, left) in device-independent pixels, as a reactive `Signal<EdgeInsets>`. Orientation flips and dynamic-island changes propagate without a rebuild. Prefer `View::safe_area_sides` for the typical per-side opt-in.",
        params: &[],
        return_type: "Signal<EdgeInsets>",
        return_type_short: "Signal<EdgeInsets>",
        category: UtilityCategory::Layout,
        snippet: "",
        _seal: (),
    }
}

inventory::submit! {
    UtilityEntry {
        name: "viewport_size",
        module_path: "idealyst",
        docs: "Reactive `Signal<ViewportSize>` carrying the host window / root view's logical size in device-independent pixels. Updates on rotation / window-resize / browser-resize. Read inside an effect or derived to subscribe; build a `current_breakpoint()`-style helper on top by comparing width against the theme's thresholds.",
        params: &[],
        return_type: "Signal<ViewportSize>",
        return_type_short: "Signal<ViewportSize>",
        category: UtilityCategory::Layout,
        snippet: "",
        _seal: (),
    }
}

inventory::submit! {
    UtilityEntry {
        name: "keyboard_inset",
        module_path: "idealyst",
        docs: "Reactive `ReadSignal<KeyboardInset>`: how much of the app root's bottom edge the soft keyboard covers once its current animation settles (`height`, 0 when hidden) plus that animation's timing (`transition`: the platform's real duration and keyboard curve on iOS/Android, an estimate on web). To keep content clear of the keyboard use the `keyboard_avoiding_view` primitive (wrap the app root, and each portal's content); read this to react in app code (hide a tab bar while typing, animate in lockstep via `transition`). Updates once per keyboard move, not per frame. Always hidden on platforms without a soft keyboard.",
        params: &[],
        return_type: "ReadSignal<KeyboardInset>",
        return_type_short: "ReadSignal<KeyboardInset>",
        category: UtilityCategory::Layout,
        snippet: "",
        _seal: (),
    }
}

inventory::submit! {
    UtilityEntry {
        name: "user_activity",
        module_path: "idealyst",
        docs: "Reactive `ReadSignal<u64>` that ticks whenever the person uses the app: a touch, click, key press, wheel, scroll or typing in a text field, in any window or portal (modals and sheets included), at most once per frame. Read it in an effect to restart an idle clock (kiosk \"still there?\", session timeout, auto-lock). The value is only a tick count; compare for change. It only observes: no event is consumed or delayed. For code without a reactive scope use `add_user_activity_listener(f)`, which returns a guard.",
        params: &[],
        return_type: "ReadSignal<u64>",
        return_type_short: "ReadSignal<u64>",
        category: UtilityCategory::Platform,
        snippet: "",
        _seal: (),
    }
}

inventory::submit! {
    UtilityEntry {
        name: "on_back",
        module_path: "idealyst",
        docs: "Handle the platform's system Back (Android's back button and gesture) for as long as the calling component is mounted: `on_back(|| BackOutcome::Consume)` keeps the app in front (a kiosk), `BackOutcome::Default` passes it on. Handlers run newest first and only see the Back that would otherwise leave the app: native navigators take Back first (a stack pops, a `back_enabled(false)` screen keeps it). When every handler passes, the platform does its default. A no-op on platforms without a system Back (iOS, desktop, terminal; a browser's Back can't be held). Outside a component use `add_back_handler(f)`, which returns a guard.",
        params: &[ParamSpec {
            name: "handler",
            type_str: "impl Fn() -> BackOutcome + 'static",
            type_short_name: "",
        }],
        return_type: "()",
        return_type_short: "()",
        category: UtilityCategory::Platform,
        snippet: "",
        _seal: (),
    }
}

inventory::submit! {
    UtilityEntry {
        name: "current_breakpoint",
        module_path: "idealyst",
        docs: "Reactive `Signal<Breakpoint>` derived from the active theme's breakpoint thresholds and `viewport_size()`. Use in `.responsive()`-style flows; prefer this over hand-comparing widths so the threshold lives in the theme, not the call site.",
        params: &[],
        return_type: "Signal<Breakpoint>",
        return_type_short: "Signal<Breakpoint>",
        category: UtilityCategory::Layout,
        snippet: "",
        _seal: (),
    }
}

inventory::submit! {
    UtilityEntry {
        name: "memo_with",
        module_path: "idealyst",
        docs: "`memo` with your own comparison deciding whether its readers run (`memo_with(|a: &Row, b: &Row| a.id == b.id, move || …)`; write the argument types). `T` still needs `PartialEq`: wrap a type that has none in `ByIdentity`. Same contract otherwise — pure body, no `.set()` inside, read-only output. See [[reactivity-in-depth]].",
        params: &[
            ParamSpec {
                name: "eq",
                type_str: "impl Fn(&T, &T) -> bool",
                type_short_name: "Fn",
            },
            ParamSpec {
                name: "f",
                type_str: "impl Fn() -> T",
                type_short_name: "Fn",
            },
        ],
        return_type: "ReadSignal<T>",
        return_type_short: "ReadSignal",
        category: UtilityCategory::Reactive,
        snippet: "let ${1:name} = memo_with(|a: &${2:T}, b: &${2:T}| ${3:a == b}, move || ${4:expr});",
        _seal: (),
    }
}

inventory::submit! {
    UtilityEntry {
        name: "untrack",
        module_path: "idealyst",
        docs: "Read signals inside `f` WITHOUT subscribing the running effect or memo to them — a deliberate snapshot. Use it when an effect must react to signal A but merely consult signal B (`effect!({ let a = a.get(); let b = untrack(|| b.get()); … })`). Suspension is global to the code region, so nested reads and cross-world reads are covered. For a single signal outside any effect, `.peek()` says the same thing more directly. See [[reactivity-in-depth]].",
        params: &[
            ParamSpec {
                name: "f",
                type_str: "impl FnOnce() -> R",
                type_short_name: "FnOnce",
            },
        ],
        return_type: "R",
        return_type_short: "R",
        category: UtilityCategory::Reactive,
        snippet: "untrack(|| ${1:signal}.get())",
        _seal: (),
    }
}

inventory::submit! {
    UtilityEntry {
        name: "on_cleanup",
        module_path: "idealyst",
        docs: "Register teardown for the RUNNING effect: `f` fires before the effect's next re-run and once more when the effect is disposed. Must be called inside an effect body — it panics otherwise (a component body is not an effect: the mount walk runs unanchored). For a component-lifetime teardown use `on_scope_drop`. See [[reactivity]].",
        params: &[
            ParamSpec {
                name: "f",
                type_str: "impl FnOnce()",
                type_short_name: "FnOnce",
            },
        ],
        return_type: "()",
        return_type_short: "()",
        category: UtilityCategory::Reactive,
        snippet: "on_cleanup(move || {\n\t$0\n});",
        _seal: (),
    }
}

inventory::submit! {
    UtilityEntry {
        name: "on_scope_drop",
        module_path: "idealyst",
        docs: "Register teardown that fires when the enclosing scope is dropped — a component's unmount, a `when` branch hiding, a navigator screen popping. Inside an effect it degrades to `on_cleanup`; inside a world but outside an effect it anchors to a dependency-free keepalive effect owned by the enclosing collector; outside any world it is inert. The right hook for releasing a platform resource a component body acquired (a listener, a timer handle, an observer). See [[reactivity-in-depth]].",
        params: &[
            ParamSpec {
                name: "f",
                type_str: "impl FnOnce()",
                type_short_name: "FnOnce",
            },
        ],
        return_type: "()",
        return_type_short: "()",
        category: UtilityCategory::Reactive,
        snippet: "on_scope_drop(move || {\n\t$0\n});",
        _seal: (),
    }
}

inventory::submit! {
    UtilityEntry {
        name: "provide",
        module_path: "idealyst",
        docs: "Publish a value to every descendant scope, keyed by its TYPE — newtype to disambiguate two values of the same type (`provide(Theme(dark))`). Owned by the providing scope and retracted when it drops, like a signal; a world-lifetime service is `unscoped(|| provide(v))`. Read it below with `inject::<T>()`. Panics outside a scope. See [[reactivity-in-depth]].",
        params: &[
            ParamSpec {
                name: "value",
                type_str: "T",
                type_short_name: "T",
            },
        ],
        return_type: "()",
        return_type_short: "()",
        category: UtilityCategory::Reactive,
        snippet: "provide(${1:value});",
        _seal: (),
    }
}

inventory::submit! {
    UtilityEntry {
        name: "inject",
        module_path: "idealyst",
        docs: "Read the nearest ancestor's `provide`d value of type `T` — `None` when no ancestor provided one (a component rendered outside the provider). Lookup walks the scope tree at call time; it does not subscribe, so provide a `Signal<T>` when descendants must react to changes. See [[reactivity-in-depth]].",
        params: &[
        ],
        return_type: "Option<T>",
        return_type_short: "Option",
        category: UtilityCategory::Reactive,
        snippet: "let ${1:value} = inject::<${2:Type}>();",
        _seal: (),
    }
}

inventory::submit! {
    UtilityEntry {
        name: "watch",
        module_path: "idealyst",
        docs: "React to signals from OUTSIDE the component tree — app init, an async callback, a platform/service install — where `effect!` has no owning scope. Runs `f` now and re-runs it whenever a signal it read changes, until the returned `Subscription` drops: `#[must_use]`, so store it, or `.leak()` for a process-lifetime pin. Inside a component body prefer `effect!`. See [[reactivity]].",
        params: &[
            ParamSpec {
                name: "f",
                type_str: "impl FnMut()",
                type_short_name: "FnMut",
            },
        ],
        return_type: "Subscription",
        return_type_short: "Subscription",
        category: UtilityCategory::Reactive,
        snippet: "let ${1:sub} = watch(move || {\n\t$0\n});",
        _seal: (),
    }
}

inventory::submit! {
    UtilityEntry {
        name: "reducer",
        module_path: "idealyst",
        docs: "Action-dispatched state: `let (state, dispatch) = reducer(initial, |state, action| next)` returns a `Signal<S>` plus a dispatch fn. Each dispatch folds on the STAGED value, so several dispatches in one turn compose; it always notifies and never subscribes the caller. Reach for it when a component's transitions are easier to name than to inline (`Increment`, `Reset`, `Load(page)`). See [[reactivity-in-depth]].",
        params: &[
            ParamSpec {
                name: "initial",
                type_str: "S",
                type_short_name: "S",
            },
            ParamSpec {
                name: "f",
                type_str: "impl Fn(&S, A) -> S",
                type_short_name: "Fn",
            },
        ],
        return_type: "(Signal<S>, impl Fn(A))",
        return_type_short: "Signal",
        category: UtilityCategory::Reactive,
        snippet: "let (${1:state}, ${2:dispatch}) = reducer(${3:initial}, |state, action| {\n\t$0\n});",
        _seal: (),
    }
}

inventory::submit! {
    UtilityEntry {
        name: "resource",
        module_path: "idealyst",
        docs: "Declarative async data keyed on signals: `resource(deps, |deps, cancel| async move { … })` runs the fetcher eagerly and again whenever `deps` (a signal, a tuple of signals, or any `Trackable`) changes, dropping the in-flight fetch future when `deps` change, when `.refetch()` runs and when the screen unmounts; dropping it aborts the `net` request or `#[server]` call inside, on every target, so no cancel wiring is needed. The fetcher may stop at any `.await`, so it must not write (saves go in `mutation`). Its second argument, a `ResourceCancel`, has `.token()`, `.cancelled()` and `.on_cancel(f)` for work the future does not own. The result is a `Resource<T, E>` read as `Loading` / `Error` / `Success` / `Idle`; `.refetch()` re-runs with the current deps. Carries the same stale-scope guard as `spawn_then`, so completion after unmount is discarded, never applied. For submit-and-settle flows use `mutation`. See [[reactivity-in-depth]].",
        params: &[
            ParamSpec {
                name: "deps",
                type_str: "impl Trackable",
                type_short_name: "Trackable",
            },
            ParamSpec {
                name: "fetcher",
                type_str: "impl Fn(D::Value, ResourceCancel) -> impl Future<Output = Result<T, E>>",
                type_short_name: "Fn",
            },
        ],
        return_type: "Resource<T, E>",
        return_type_short: "Resource",
        category: UtilityCategory::Reactive,
        snippet: "let ${1:data} = resource(${2:deps}, |${3:deps}, _cancel| async move {\n\t$0\n});",
        _seal: (),
    }
}

inventory::submit! {
    UtilityEntry {
        name: "mutation",
        module_path: "idealyst",
        docs: "Callback-driven async state for submit-and-settle flows: `let save = mutation(|input| async move { … })`, then `save.trigger(value)` from a handler and read `save.loading()` / the settled result in the UI. `Clone` — capture it into several closures; clones share one state slot. Anchors to the registering scope like `resource`, so do not trigger it after its creating component unmounts. What a second trigger does while a run is in flight is set with `.concurrency(Concurrency::All | Latest | IgnoreWhileBusy | Queue)` (default `All`); `.named(\"id\")` gives tests a name to wait on; `try_trigger(value)` returns whether it ran or queued and `try_run(value)` returns `None` when the trigger was ignored or dropped. See [[reactivity-in-depth]].",
        params: &[
            ParamSpec {
                name: "handler",
                type_str: "impl Fn(I) -> impl Future<Output = Result<T, E>>",
                type_short_name: "Fn",
            },
        ],
        return_type: "Mutation<I, T, E>",
        return_type_short: "Mutation",
        category: UtilityCategory::Reactive,
        snippet: "let ${1:save} = mutation(|${2:input}| async move {\n\t$0\n});",
        _seal: (),
    }
}

inventory::submit! {
    UtilityEntry {
        name: "mutation_with_cancel",
        module_path: "idealyst",
        docs: "`mutation` whose handler also receives the run's `ResourceCancel`: `let upload = mutation_with_cancel(|input, cancel| async move { … })`. Use `cancel.token()`, `cancel.cancelled()` or `cancel.on_cancel(f)` for work the handler's future does not own. Takes the same `.concurrency(Concurrency::…)` and `.named(\"id\")` as `mutation`. See [[reactivity-in-depth]].",
        params: &[
            ParamSpec {
                name: "handler",
                type_str: "impl Fn(I, ResourceCancel) -> impl Future<Output = Result<T, E>>",
                type_short_name: "Fn",
            },
        ],
        return_type: "Mutation<I, T, E>",
        return_type_short: "Mutation",
        category: UtilityCategory::Reactive,
        snippet: "let ${1:save} = mutation_with_cancel(|${2:input}, ${3:cancel}| async move {\n\t$0\n});",
        _seal: (),
    }
}

inventory::submit! {
    UtilityEntry {
        name: "after_ms_scoped",
        module_path: "idealyst",
        docs: "One-shot timer that DIES WITH THE REGISTERING SCOPE: `after_ms_scoped(delay_ms, move || …)` fires once after `delay_ms` unless the component (or `when` branch, or screen) that registered it has been torn down. Re-enters the registering scope on fire, so a nested re-arm attaches to the same anchor. The only author-facing timer — the older `idealyst::scheduling::*` spellings are crate-private. See [[reactivity-in-depth]].",
        params: &[
            ParamSpec {
                name: "delay_ms",
                type_str: "i32",
                type_short_name: "i32",
            },
            ParamSpec {
                name: "f",
                type_str: "impl FnOnce()",
                type_short_name: "FnOnce",
            },
        ],
        return_type: "()",
        return_type_short: "()",
        category: UtilityCategory::Reactive,
        snippet: "after_ms_scoped(${1:delay_ms}, move || {\n\t$0\n});",
        _seal: (),
    }
}

inventory::submit! {
    UtilityEntry {
        name: "raf_loop_scoped",
        module_path: "idealyst",
        docs: "Recurring animation-frame loop that dies with the registering scope: `raf_loop_scoped(move || …)` runs `f` every frame until the component unmounts. For value animation prefer `animated!` + an animator; reach for this when something must be sampled per frame (a scroll-linked read, a canvas redraw). See [[reactivity-in-depth]].",
        params: &[
            ParamSpec {
                name: "f",
                type_str: "impl FnMut()",
                type_short_name: "FnMut",
            },
        ],
        return_type: "()",
        return_type_short: "()",
        category: UtilityCategory::Reactive,
        snippet: "raf_loop_scoped(move || {\n\t$0\n});",
        _seal: (),
    }
}

inventory::submit! {
    UtilityEntry {
        name: "watch_signal",
        module_path: "runtime_vocabulary::robot",
        docs: "Expose a signal (or `ReadSignal` / `Memo`, value `Debug`) to the robot bridge by name, so a test reads it (`app.signal(name).assert_eq(…)`, the `read_signal` MCP tool). Call where effect creation is legal — a component body or the root build; the entry lives as long as that scope. No `cfg`: inert outside robot builds. See the [[testing]] guide.",
        params: &[
            ParamSpec {
                name: "name",
                type_str: "impl Into<String>",
                type_short_name: "String",
            },
            ParamSpec {
                name: "signal",
                type_str: "S: WatchTarget<T>",
                type_short_name: "S",
            },
        ],
        return_type: "()",
        return_type_short: "()",
        category: UtilityCategory::Platform,
        snippet: "runtime_vocabulary::robot::watch_signal(\"${1:name}\", ${2:signal});",
        _seal: (),
    }
}

inventory::submit! {
    UtilityEntry {
        name: "watch_signal_writable",
        module_path: "runtime_vocabulary::robot",
        docs: "`watch_signal` for a `Signal<T>` the bridge may also set (`write_signal`; the value arrives as JSON, so `T: Deserialize`). No `cfg`: inert outside robot builds. See the [[testing]] guide.",
        params: &[
            ParamSpec {
                name: "name",
                type_str: "impl Into<String>",
                type_short_name: "String",
            },
            ParamSpec {
                name: "signal",
                type_str: "Signal<T>",
                type_short_name: "Signal",
            },
        ],
        return_type: "()",
        return_type_short: "()",
        category: UtilityCategory::Platform,
        snippet: "runtime_vocabulary::robot::watch_signal_writable(\"${1:name}\", ${2:signal});",
        _seal: (),
    }
}

inventory::submit! {
    UtilityEntry {
        name: "is_test_driven",
        module_path: "runtime_vocabulary::robot",
        docs: "Whether an external test driver (`idealyst test`) owns this app — an in-app self-test or demo autoplay should stand down when it does. `false` outside robot builds. No `cfg` needed. See the [[testing]] guide.",
        params: &[],
        return_type: "bool",
        return_type_short: "bool",
        category: UtilityCategory::Platform,
        snippet: "if !runtime_vocabulary::robot::is_test_driven() {\n\t$0\n}",
        _seal: (),
    }
}

inventory::submit! {
    UtilityEntry {
        name: "register",
        module_path: "runtime_vocabulary::robot_fn",
        docs: "Register a `#[robot_fn]` so a test can call it by name (`app.call_function(name, json!({…}))`, the `call_function` MCP tool): `robot_fn::register(seed_inbox::robot())`, at boot on the UI thread. No `cfg`: drops what it is given outside robot builds. See the [[testing]] guide.",
        params: &[
            ParamSpec {
                name: "function",
                type_str: "RobotFunction",
                type_short_name: "RobotFunction",
            },
        ],
        return_type: "()",
        return_type_short: "()",
        category: UtilityCategory::Platform,
        snippet: "runtime_vocabulary::robot_fn::register(${1:function}::robot());",
        _seal: (),
    }
}
