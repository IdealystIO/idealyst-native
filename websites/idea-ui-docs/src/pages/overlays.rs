//! Overlays — Tooltip, Popover, HoverCard, Modal, Collapsible, Alert, Toast.
//!
//! Each `pub fn name() -> Element` returns the page **body only** — a
//! column of demo `Section`s wrapped by `crate::pages::body`. The central
//! page frame in `lib.rs` renders the group overline, title, status badge,
//! lead, and the Usage code panel, so bodies never add their own
//! title/lead/scroll wrapper.

use std::rc::Rc;

use runtime_core::primitives::portal::{AnchorTarget, ElementAlign, ElementSide};
use runtime_core::{memo, rx, signal, ui, Element, PressableHandle, Ref};
use idea_ui::{
    push_toast, push_toast_with, tone, typography_kind, variant, Alert, AlertClose, Button,
    Collapsible, CollapsibleAppearance, CollapsibleChevronSide, CollapsibleTransition, Field, HoverCard, Icon, IconButton, Modal, ModalPresentation, Popover, Stack, StackAxis, StackGap, StackJustify,
    Progress, Toast, ToastHost, ToastPlacement, ToastVariant, Tooltip, Typography,
};

use crate::pages::body;
use crate::shell::{Callout, CodePanel, DemoSurface, Prop, PropsTable, Section, P};

// =============================================================================
// Tooltip
// =============================================================================

pub fn tooltip() -> Element {
    body(vec![ui! {
        Stack(gap = StackGap::Xl) {
            Section(title = "Live demo".to_string()) {
                P(content = "The Tooltip wraps its trigger and shows itself — hover the \
                    button (desktop/web) to reveal the bubble; on touch it appears on \
                    long-press and auto-dismisses. No host open-state signal.".to_string())
                DemoSurface {
                    Tooltip(text = "Resets everything to defaults".to_string()) {
                        Button(
                            label = "Hover me".to_string(),
                            on_click = (Rc::new(|| {}) as Rc<dyn Fn()>),
                            tone = tone::Neutral,
                            variant = variant::Soft,
                        )
                    }
                }
                P(content = "The bubble is a surface box clamped to 260px, so a hint too \
                    long for one line wraps inside it.".to_string())
                DemoSurface {
                    Tooltip(text = "1 timesheet item needs to be resolved before you can \
                        finalize. Click to see the list.".to_string()) {
                        Button(
                            label = "Long hint".to_string(),
                            on_click = (Rc::new(|| {}) as Rc<dyn Fn()>),
                            tone = tone::Neutral,
                            variant = variant::Soft,
                        )
                    }
                }
            }

            Section(title = "Delay".to_string()) {
                P(content = "The first tooltip waits delay_ms (500 by default) with the \
                    pointer resting on its trigger, so sweeping across a toolbar shows \
                    nothing. Once one has shown, the next shows the moment the pointer \
                    reaches its trigger — move along the row below. The tooltips go back \
                    to waiting skip_delay_ms (300 by default) after the pointer leaves a \
                    shown one without reaching another.".to_string())
                DemoSurface {
                    Stack(axis = StackAxis::Row, gap = StackGap::Xs, justify = StackJustify::Center, wrap = true) {
                        for label in ["Cut", "Copy", "Paste", "Delete"] {
                            Tooltip(text = format!("{label} the selection")) {
                                Button(
                                    label = label.to_string(),
                                    on_click = (Rc::new(|| {}) as Rc<dyn Fn()>),
                                    tone = tone::Neutral,
                                    variant = variant::Soft,
                                )
                            }
                        }
                    }
                }
            }

            Section(title = "Placement".to_string()) {
                P(content = "side picks which edge of the trigger the bubble sits on — \
                    Above (the default), Below, Start, or End. offset is the gap in px \
                    between the two.".to_string())
                DemoSurface {
                    Stack(axis = StackAxis::Row, gap = StackGap::Md, justify = StackJustify::Center, wrap = true) {
                        Tooltip(text = "side = Above".to_string(), side = ElementSide::Above) {
                            Button(
                                label = "Above".to_string(),
                                on_click = (Rc::new(|| {}) as Rc<dyn Fn()>),
                                tone = tone::Neutral,
                                variant = variant::Soft,
                            )
                        }
                        Tooltip(text = "side = Below".to_string(), side = ElementSide::Below) {
                            Button(
                                label = "Below".to_string(),
                                on_click = (Rc::new(|| {}) as Rc<dyn Fn()>),
                                tone = tone::Neutral,
                                variant = variant::Soft,
                            )
                        }
                        Tooltip(text = "side = Start".to_string(), side = ElementSide::Start) {
                            Button(
                                label = "Start".to_string(),
                                on_click = (Rc::new(|| {}) as Rc<dyn Fn()>),
                                tone = tone::Neutral,
                                variant = variant::Soft,
                            )
                        }
                        Tooltip(text = "side = End".to_string(), side = ElementSide::End) {
                            Button(
                                label = "End".to_string(),
                                on_click = (Rc::new(|| {}) as Rc<dyn Fn()>),
                                tone = tone::Neutral,
                                variant = variant::Soft,
                            )
                        }
                    }
                }
                P(content = "align slides the bubble along that edge. With side = Below, \
                    Start lines the bubble's left edge up with the trigger's, Center \
                    (the default) centers it, End lines up the right edges. It reads on a \
                    bubble wider than its trigger.".to_string())
                DemoSurface {
                    Stack(axis = StackAxis::Row, gap = StackGap::Md, justify = StackJustify::Center, wrap = true) {
                        Tooltip(
                            text = "align = Start — left edges line up".to_string(),
                            side = ElementSide::Below,
                            align = ElementAlign::Start,
                        ) {
                            Button(
                                label = "Start".to_string(),
                                on_click = (Rc::new(|| {}) as Rc<dyn Fn()>),
                                tone = tone::Neutral,
                                variant = variant::Soft,
                            )
                        }
                        Tooltip(
                            text = "align = Center — centered on the trigger".to_string(),
                            side = ElementSide::Below,
                            align = ElementAlign::Center,
                        ) {
                            Button(
                                label = "Center".to_string(),
                                on_click = (Rc::new(|| {}) as Rc<dyn Fn()>),
                                tone = tone::Neutral,
                                variant = variant::Soft,
                            )
                        }
                        Tooltip(
                            text = "align = End — right edges line up".to_string(),
                            side = ElementSide::Below,
                            align = ElementAlign::End,
                        ) {
                            Button(
                                label = "End".to_string(),
                                on_click = (Rc::new(|| {}) as Rc<dyn Fn()>),
                                tone = tone::Neutral,
                                variant = variant::Soft,
                            )
                        }
                    }
                }
            }

            Section(title = "Staying on screen".to_string()) {
                P(content = "side and align are a request, not a guarantee. On web the \
                    bubble is measured before it is placed: if the requested side has no \
                    room and the opposite side has more, it flips there, and the result is \
                    then clamped so the whole bubble stays inside the viewport with an 8px \
                    gutter at every edge. A tooltip does not render half off-screen.".to_string())
                P(content = "To watch it work, narrow the window until these triggers sit \
                    near an edge and hover them again — the bubbles slide inward instead \
                    of overflowing. For the flip, scroll the Placement row above until its \
                    Below trigger sits at the bottom of the window: with no room under it, \
                    the bubble opens above the trigger instead.".to_string())
                DemoSurface {
                    Stack(axis = StackAxis::Row, gap = StackGap::Md, justify = StackJustify::Between, wrap = true) {
                        Tooltip(
                            text = "Anchored Start — flips to the other side when the \
                                left edge runs out of room.".to_string(),
                            side = ElementSide::Start,
                        ) {
                            Button(
                                label = "Left edge".to_string(),
                                on_click = (Rc::new(|| {}) as Rc<dyn Fn()>),
                                tone = tone::Neutral,
                                variant = variant::Soft,
                            )
                        }
                        Tooltip(
                            text = "Wider than its trigger and anchored to the right — \
                                the clamp keeps it on screen.".to_string(),
                            side = ElementSide::Below,
                            align = ElementAlign::Start,
                        ) {
                            Button(
                                label = "Right edge".to_string(),
                                on_click = (Rc::new(|| {}) as Rc<dyn Fn()>),
                                tone = tone::Neutral,
                                variant = variant::Soft,
                            )
                        }
                    }
                }
                Callout(label = "Native placement".to_string()) {
                    P(content = "The side/align geometry is shared code — every backend \
                        computes the bubble's corner the same way. The measured flip and \
                        viewport clamp on top of it run on web and on the desktop GPU \
                        backend; the iOS, macOS and Android anchor trackers currently \
                        re-pin to the requested side without them, so near a screen edge \
                        a native bubble can still overflow.".to_string())
                }
            }

            Section(title = "Props".to_string()) {
                PropsTable(rows = vec![
                    Prop { name: "text",       ty: "Reactive<String>", desc: "Bubble text. Static or live." },
                    Prop { name: "children",   ty: "Vec<Element>",     desc: "The trigger the tooltip wraps and anchors to." },
                    Prop { name: "side",       ty: "ElementSide",      desc: "Which side of the trigger the bubble sits on. Default: Above." },
                    Prop { name: "align",      ty: "ElementAlign",     desc: "Alignment along the anchor edge. Default: Center." },
                    Prop { name: "offset",     ty: "f32",              desc: "Gap in px between the trigger and the bubble. Default: 6." },
                    Prop { name: "dismiss_ms", ty: "u32",              desc: "How long a long-press (touch) tooltip stays up before auto-dismissing. Ignored for hover. Default: 1800." },
                    Prop { name: "delay_ms", ty: "u32",                desc: "How long the pointer rests on the trigger before the bubble shows, when no tooltip is warm. Ignored for touch. Default: 500." },
                    Prop { name: "skip_delay_ms", ty: "u32",           desc: "After the pointer leaves a shown tooltip, how long the next tooltip still shows at once. 0 makes every tooltip wait its delay. Ignored for touch. Default: 300." },
                    Prop { name: "disabled", ty: "bool",               desc: "No bubble while true, for a hint that applies in only one state of its trigger. Reactive. Default: false." },
                ])
            }

            Section(title = "Recipe".to_string()) {
                P(content = "Wrap the trigger in a Tooltip and give it text — it manages \
                    its own visibility (hover on desktop, long-press on touch).".to_string())
                CodePanel(src = r##"ui! {
    Tooltip(text = "Resets to defaults".into()) {
        IconButton(glyph = "?".into(), on_press = move || reset())
    }
}"##.to_string())
            }

            Callout(label = "Tooltip vs Popover".to_string()) {
                P(content = "Tooltip is a hint bubble — non-interactive, no backdrop, no \
                    focus trap. The bubble is a bordered surface box holding one line of \
                    text, clamped to 260px so a long hint wraps inside it. When you need \
                    clickable content (menu items, a form), reach for Popover \
                    instead — or HoverCard when the rich content should open on \
                    hover.".to_string())
            }
        }
    }])
}

// =============================================================================
// Popover
// =============================================================================

pub fn popover() -> Element {
    let open = signal(false);
    let trigger: Ref<PressableHandle> = Ref::new();
    let on_toggle: Rc<dyn Fn()> = Rc::new(move || open.set(!open.get()));
    let on_dismiss: Rc<dyn Fn()> = Rc::new(move || open.set(false));

    body(vec![ui! {
        Stack(gap = StackGap::Xl) {
            Section(title = "Live demo".to_string()) {
                P(content = "Click the trigger to open a scrim-less menu anchored to it. A tap \
                    anywhere off the surface (or Escape) dismisses.".to_string())
                DemoSurface {
                    Button(
                        label = "Open menu".to_string(),
                        on_click = on_toggle,
                        tone = tone::Neutral,
                        variant = variant::Soft,
                        bind_to = Some(trigger),
                    )
                    if open.get() {
                        Popover(
                            target = Some(AnchorTarget::from(trigger)),
                            side = ElementSide::Below,
                            align = ElementAlign::Start,
                            offset = 6.0,
                            on_dismiss = Some(on_dismiss.clone()),
                        ) {
                            Stack(gap = StackGap::Xs) {
                                Typography(content = "Edit".to_string())
                                Typography(content = "Duplicate".to_string())
                                Typography(content = "Delete".to_string(), tone = Some(tone::Danger.into()))
                            }
                        }
                    }
                }
            }

            Section(title = "Anchoring vs portaling".to_string()) {
                P(content = "Popover uses the framework's anchored_overlay primitive — the \
                    surface is portaled to the document body (so it escapes parent overflow \
                    and stacking contexts) but positioned relative to the bound trigger Ref. \
                    Scrolling the trigger's container moves the popover with it; resizing the \
                    window re-runs positioning.".to_string())
            }

            Section(title = "Props".to_string()) {
                PropsTable(rows = vec![
                    Prop { name: "target",     ty: "Option<AnchorTarget>", desc: "Element to anchor against — AnchorTarget::from(some_ref). A None target renders nothing (the host gates open-state)." },
                    Prop { name: "side",       ty: "ElementSide",          desc: "Which side of the target the popover sits on. Default: Below." },
                    Prop { name: "align",      ty: "ElementAlign",         desc: "Alignment along the anchor's edge. Default: Start." },
                    Prop { name: "offset",     ty: "f32",                  desc: "Gap in px between the anchor and the popover. Default: 4." },
                    Prop { name: "min_width",  ty: "f32",                  desc: "Narrowest the surface may be, in px. Default: 180. 0.0 sizes the popover to its content." },
                    Prop { name: "on_dismiss", ty: "Option<Rc<dyn Fn()>>", desc: "Fires on Escape and on an outside click. Flip your open-state signal here. Unset → can't self-dismiss." },
                ])
            }

            Section(title = "Recipe — context menu".to_string()) {
                CodePanel(src = r##"let trigger: Ref<PressableHandle> = Ref::new();
let open = signal(false);

ui! {
    Button(
        label = "More".into(),
        on_click = move || open.update(|v| *v = !*v),
        tone = tone::Neutral,
        variant = variant::Soft,
        bind_to = Some(trigger),
    )
    if open.get() {
        Popover(
            target = Some(AnchorTarget::from(trigger)),
            side = ElementSide::Below,
            align = ElementAlign::Start,
            offset = 6.0,
            on_dismiss = Some(Rc::new(move || open.set(false))),
        ) {
            Stack(gap = StackGap::Xs) {
                Typography(content = "Edit".into())
                Typography(content = "Duplicate".into())
                Typography(content = "Delete".into(), tone = Some(tone::Danger.into()))
            }
        }
    }
}"##.to_string())
            }
        }
    }])
}

// =============================================================================
// HoverCard
// =============================================================================

/// Per-scope progress of one heading — the demo card's table rows.
const SCOPES: [(&str, &str); 3] = [("Drilling", "64%"), ("Bolting", "40%"), ("Shotcrete", "12%")];

pub fn hover_card() -> Element {
    body(vec![ui! {
        Stack(gap = StackGap::Xl) {
            Section(title = "Live demo".to_string()) {
                P(content = "Rest the pointer on the progress bar: after a short delay a card \
                    with the per-scope breakdown opens below it. Move into the card and it \
                    stays open; leave both and it closes. On touch, long-press the bar, and \
                    tap anywhere else to close it.".to_string())
                DemoSurface {
                    Stack(gap = StackGap::Xs) {
                        Typography(content = "Heading 4 — 52% complete".to_string())
                        HoverCard(
                            content = || ui! {
                                Stack(gap = StackGap::Xs) {
                                    Typography(content = "By scope".to_string(), muted = true)
                                    for (scope, pct) in SCOPES {
                                        Stack(axis = StackAxis::Row, gap = StackGap::Lg, justify = StackJustify::Between) {
                                            Typography(content = scope.to_string())
                                            Typography(content = pct.to_string())
                                        }
                                    }
                                }
                            },
                        ) {
                            Progress(value = 0.52f32, tone = tone::Primary)
                        }
                    }
                }
            }

            Section(title = "How it behaves".to_string()) {
                P(content = "Pointer: resting on the trigger for open_delay_ms opens the card; \
                    leaving both the trigger and the card for close_delay_ms closes it. The \
                    close delay is what lets the pointer cross the gap between the two. A \
                    quick pass over the trigger opens nothing.".to_string())
                P(content = "Touch: there is no hover with a finger, so a long-press opens the \
                    card at once. While it is up, a transparent layer behind it takes the \
                    next tap off the card and closes it.".to_string())
                P(content = "Escape closes the card. The card takes no focus and has no \
                    backdrop when opened by the pointer, so the page and the trigger stay \
                    clickable and scrollable. Placement (side, align, offset) and staying on \
                    screen work as for Tooltip and Popover.".to_string())
                P(content = "Keyboard: focusing the trigger with Tab opens the card at once — \
                    no open delay. Moving focus away closes it after close_delay_ms, unless \
                    focus moved into the card. A click that happens to focus the trigger \
                    does not count; only keyboard focus does.".to_string())
                Callout(label = "Keyboard".to_string()) {
                    P(content = "The trigger has to be focusable for this: a card around a \
                        Button opens on Tab, one around a bare Progress cannot. Buttons take \
                        Tab focus on web, macOS (with Full Keyboard Access) and Android; on \
                        Linux, Windows and iOS only text inputs do. Don't put anything only \
                        in a HoverCard that a keyboard or screen-reader user needs.".to_string())
                }
            }

            Section(title = "Props".to_string()) {
                PropsTable(rows = vec![
                    Prop { name: "content",        ty: "HoverCardContent",      desc: "Builds the card body: content = move || ui! { … }. Rebuilt on every open." },
                    Prop { name: "children",       ty: "Vec<Element>",          desc: "The trigger the card wraps and anchors to." },
                    Prop { name: "side",           ty: "ElementSide",           desc: "Which side of the trigger the card sits on. Default: Below." },
                    Prop { name: "align",          ty: "ElementAlign",          desc: "Alignment along the anchor edge. Default: Start." },
                    Prop { name: "offset",         ty: "f32",                   desc: "Gap in px between the trigger and the card. Default: 6 (HOVER_CARD_DEFAULT_OFFSET)." },
                    Prop { name: "open_delay_ms",  ty: "u32",                   desc: "How long the pointer rests on the trigger before the card opens. Default: 400 (HOVER_CARD_OPEN_DELAY_MS). Long-press opens at once." },
                    Prop { name: "close_delay_ms", ty: "u32",                   desc: "How long after the pointer leaves both trigger and card before it closes. Default: 200 (HOVER_CARD_CLOSE_DELAY_MS)." },
                    Prop { name: "disabled",       ty: "bool",                  desc: "While true nothing opens the card, and turning it on closes an open one. Reactive: disabled = dragging suppresses the card during a drag. Default: false." },
                    Prop { name: "test_id",        ty: "Option<&'static str>",  desc: "Robot test id on the trigger wrapper (the view that takes the hover and the long-press)." },
                    Prop { name: "card_test_id",   ty: "Option<&'static str>",  desc: "Robot test id on the card surface, present while the card is open." },
                    Prop { name: "styles",         ty: "HoverCardSlotStyles",   desc: "Per-call-site override of the card slot (background, padding, radius, border)." },
                ])
            }

            Section(title = "Recipe".to_string()) {
                CodePanel(src = r##"ui! {
    HoverCard(
        // Rebuilt on every open, so it reads the breakdown fresh.
        content = move || {
            let rows: Vec<(String, String)> = breakdown.get();
            ui! {
                Stack(gap = StackGap::Xs) {
                    for (scope, pct) in rows {
                        Stack(axis = StackAxis::Row, justify = StackJustify::Between) {
                            Typography(content = scope)
                            Typography(content = pct)
                        }
                    }
                }
            }
        },
        test_id = Some("heading-progress"),
        card_test_id = Some("heading-breakdown"),
    ) {
        Progress(value = done)
    }
}"##.to_string())
            }

            Callout(label = "HoverCard vs Tooltip vs Popover".to_string()) {
                P(content = "Tooltip: one line of hint text on hover. HoverCard: any content on \
                    hover, and the pointer can move into it. Popover: opens on click, owns an \
                    open-state signal, and closes on a click anywhere outside — use it for \
                    menus and forms.".to_string())
            }
        }
    }])
}

// =============================================================================
// Modal
// =============================================================================

pub fn modal() -> Element {
    let open = signal(false);
    let on_open: Rc<dyn Fn()> = Rc::new(move || open.set(true));
    let on_close: Rc<dyn Fn()> = Rc::new(move || open.set(false));
    let content_close = on_close.clone();

    // The top-anchored demo: a command palette whose result list grows and
    // shrinks as the query changes, so the card's height moves while the
    // user types.
    let palette_open = signal(false);
    let on_palette_open: Rc<dyn Fn()> = Rc::new(move || palette_open.set(true));
    let on_palette_close: Rc<dyn Fn()> = Rc::new(move || palette_open.set(false));
    let query = signal(String::new());

    // The fixed header/footer demo: a form longer than the modal's height
    // cap, so the body scrolls while the title and actions stay put.
    let form_open = signal(false);
    let on_form_open: Rc<dyn Fn()> = Rc::new(move || form_open.set(true));
    let on_form_close: Rc<dyn Fn()> = Rc::new(move || form_open.set(false));
    let footer_close = on_form_close.clone();

    body(vec![ui! {
        Stack(gap = StackGap::Xl) {
            Section(title = "Live demo".to_string()) {
                P(content = "A viewport-centered overlay with a dimming, dismiss-on-tap scrim. \
                    The surface fades and slides in, caps to the viewport, and scrolls \
                    internally when its content is taller than the screen.".to_string())
                DemoSurface {
                    Button(
                        label = "Open modal".to_string(),
                        on_click = on_open,
                        tone = tone::Primary,
                        variant = variant::Filled,
                    )
                    Modal(
                        open = open,
                        on_dismiss = Some(on_close.clone()),
                        content = move || ui! {
                            Stack(gap = StackGap::Md) {
                                Typography(content = "Confirm".to_string(), kind = typography_kind::H3)
                                Typography(
                                    content = "Tap outside, press Escape, or use the buttons \
                                        below to dismiss.".to_string(),
                                    muted = true,
                                )
                                Stack(axis = StackAxis::Row, wrap = true, gap = StackGap::Sm) {
                                    Button(
                                        label = "Cancel".to_string(),
                                        on_click = content_close.clone(),
                                        tone = tone::Neutral,
                                        variant = variant::Soft,
                                    )
                                    Button(
                                        label = "Confirm".to_string(),
                                        on_click = content_close.clone(),
                                        tone = tone::Primary,
                                        variant = variant::Filled,
                                    )
                                }
                            }
                        },
                    )
                }
            }

            Section(title = "Pattern".to_string()) {
                P(content = "Modal is controlled — the host owns a Signal<bool> and passes it as \
                    `open`. The Modal is ALWAYS mounted (no `if open { … }` gate): flipping \
                    `open` false plays the exit animation and then unmounts via presence. \
                    `content` is a closure (not a `{ }` block) because it's rebuilt fresh on \
                    each open. on_dismiss (backdrop tap / Escape / back) fires the host's \
                    close.".to_string())
                CodePanel(src = r##"let open = signal(false);
let on_close: Rc<dyn Fn()> = Rc::new(move || open.set(false));

ui! {
    Button(label = "Open".into(), on_click = move || open.set(true),
           tone = tone::Primary, variant = variant::Filled)
    // Always mounted — no `if open { … }`. presence animates the exit.
    Modal(
        open = open,
        on_dismiss = Some(on_close.clone()),
        content = move || ui! {
            Typography(content = "Confirm".into(), kind = typography_kind::H3)
            Typography(content = "Are you sure?".into())
            Button(label = "OK".into(), on_click = on_close.clone(),
                   tone = tone::Primary, variant = variant::Filled)
        },
    )
}"##.to_string())
            }

            Section(title = "Top-anchored (command palette)".to_string()) {
                P(content = "A centered card re-centers whenever its height changes, so a search \
                    field at its top moves under the caret as the results filter. \
                    `presentation = ModalPresentation::Top` pins the card's top edge a fixed \
                    distance below the top of the safe area (`top_offset`, default 15% of the \
                    safe height) and centers it horizontally; the card grows downward, caps to \
                    the room below the offset, then scrolls. Type in the demo: the field stays \
                    put as the list changes length. `autofocus = true` on the Field puts the \
                    caret in it as the palette opens — no timer: focus waits until the \
                    modal's content is on screen.".to_string())
                DemoSurface {
                    Button(
                        label = "Open palette".to_string(),
                        on_click = on_palette_open,
                        tone = tone::Neutral,
                        variant = variant::Soft,
                    )
                    Modal(
                        open = palette_open,
                        presentation = ModalPresentation::Top,
                        on_dismiss = Some(on_palette_close.clone()),
                        content = move || {
                            let on_query: Rc<dyn Fn(String)> = Rc::new(move |v| query.set(v));
                            let results = memo(move || {
                                let q = query.get().to_lowercase();
                                ["Open file", "Go to line", "Toggle theme", "Close window"]
                                    .into_iter()
                                    .filter(|n| n.to_lowercase().contains(&q))
                                    .collect::<Vec<&'static str>>()
                            });
                            ui! {
                                Stack(gap = StackGap::Sm) {
                                    Field(
                                        value = query,
                                        on_change = on_query,
                                        placeholder = Some("Search commands…".to_string()),
                                        autofocus = true,
                                    )
                                    for name in results, key = name.to_string() {
                                        Typography(content = name.to_string())
                                    }
                                }
                            }
                        },
                    )
                }
                CodePanel(src = r##"Modal(
    open = open,
    presentation = ModalPresentation::Top,
    // top_offset = Some(96.0),   // optional; default is 15% of the safe height
    on_dismiss = Some(on_close.clone()),
    content = move || ui! {
        Field(value = query, on_change = on_query.clone(),
              placeholder = Some("Search commands…".into()),
              autofocus = true)   // focused as the palette opens
        // results — the card grows downward as these change
    },
)"##.to_string())
            }

            Section(title = "Fixed header and footer".to_string()) {
                P(content = "`header` and `footer` render outside the modal's scroller, pinned to \
                    the top and bottom of the surface. When the content is taller than the \
                    modal's height cap, only `content` scrolls — the title and the Save button \
                    stay in view. Both are closures like `content`, and either can be left \
                    unset. Their looks are the `header` and `footer` slots of \
                    `ModalSlotStyles`. An app that sizes something else to the modal can read \
                    the cap from `modal_max_height(presentation, safe_height, top_offset)`.".to_string())
                DemoSurface {
                    Button(
                        label = "Open form".to_string(),
                        on_click = on_form_open,
                        tone = tone::Neutral,
                        variant = variant::Soft,
                    )
                    Modal(
                        open = form_open,
                        on_dismiss = Some(on_form_close.clone()),
                        header = move || ui! {
                            Typography(content = "Edit crew member".to_string(), kind = typography_kind::H3)
                        },
                        content = move || ui! {
                            Stack(gap = StackGap::Md) {
                                for i in 1..=24 {
                                    Typography(content = format!("Field {i}"))
                                }
                            }
                        },
                        footer = move || {
                            let close = footer_close.clone();
                            let save = footer_close.clone();
                            ui! {
                                Stack(axis = StackAxis::Row, justify = StackJustify::End, gap = StackGap::Sm) {
                                    Button(
                                        label = "Cancel".to_string(),
                                        on_click = close,
                                        tone = tone::Neutral,
                                        variant = variant::Soft,
                                    )
                                    Button(
                                        label = "Save".to_string(),
                                        on_click = save,
                                        tone = tone::Primary,
                                        variant = variant::Filled,
                                    )
                                }
                            }
                        },
                    )
                }
                CodePanel(src = r##"Modal(
    open = open,
    on_dismiss = Some(on_close.clone()),
    header = move || ui! {
        Typography(content = "Edit crew member".into(), kind = typography_kind::H3)
    },
    content = move || ui! { /* a long form — only this scrolls */ },
    footer = move || ui! {
        Button(label = "Save".into(), on_click = on_save.clone(),
               tone = tone::Primary, variant = variant::Filled)
    },
)"##.to_string())
            }

            Section(title = "Props".to_string()) {
                PropsTable(rows = vec![
                    Prop { name: "open",             ty: "Reactive<bool>",       desc: "Open state — pass your Signal<bool>. Always mounted; flipping false animates out then unmounts. Do NOT wrap in `if open { … }`." },
                    Prop { name: "content",          ty: "ModalContent",         desc: "Builds the scrolling modal body (a closure, rebuilt fresh on each open). Author as content = move || ui! { … }." },
                    Prop { name: "header",           ty: "ModalSection",         desc: "Optional fixed section above the body that never scrolls (title, close button). Author as header = move || ui! { … }. Unset by default." },
                    Prop { name: "footer",           ty: "ModalSection",         desc: "Optional fixed section below the body that never scrolls (Save / Cancel). Author as footer = move || ui! { … }. Unset by default." },
                    Prop { name: "on_dismiss",       ty: "Option<Rc<dyn Fn()>>", desc: "Fires on backdrop tap (unless overridden), Escape, or back. Flip your open-state signal here." },
                    Prop { name: "on_backdrop_press", ty: "Option<Rc<dyn Fn()>>", desc: "Intercepts the backdrop tap. Unset → falls back to on_dismiss when dismissable." },
                    Prop { name: "dismissable",      ty: "bool",                 desc: "true (default) lets the backdrop tap and Escape dismiss; false makes the backdrop inert unless on_backdrop_press is set." },
                    Prop { name: "width",            ty: "f32",                  desc: "Desired surface width on a roomy viewport (DIPs). Capped to the viewport reactively so it never overflows a phone. Default: 520." },
                    Prop { name: "presentation",     ty: "ModalPresentation",    desc: "Centered (default) card, Top (card pinned below the top of the safe area, growing downward), Sheet (full-width, pinned to the bottom), or FullScreen (the whole viewport, no scrim; the phone form of a long form)." },
                    Prop { name: "top_offset",       ty: "Option<f32>",          desc: "Top only: DIPs from the top of the safe area to the card's top edge. None = 15% of the safe height. Gives way on a viewport too short to fit it." },
                ])
            }

            Callout(label = "Dismissal is delegated".to_string()) {
                P(content = "idea-ui's Modal leaves the meaning of \"dismiss\" to you: it routes \
                    the gesture to your on_dismiss and lets the host close. That keeps the \
                    backdrop tap, Escape, and an explicit Close button all flowing through one \
                    signal, and lets you intercept (confirm-before-close) without fighting the \
                    component.".to_string())
            }
        }
    }])
}

// =============================================================================
// Collapsible
// =============================================================================

pub fn collapsible() -> Element {
    body(vec![ui! {
        Stack(gap = StackGap::Xl) {
            Section(title = "Live demo".to_string()) {
                P(content = "Click the header to toggle. The body always stays mounted; \
                    visibility flows through a measured animation (or an instant Snap) per \
                    the transition prop.".to_string())
                collapsible_demo_measured()
            }

            Section(title = "Custom header and trailing action".to_string()) {
                P(content = "`header` replaces the title inside the toggle — here an icon over a \
                    name and a count. `trailing` sits at the end of the header row OUTSIDE the \
                    toggle, so pressing it does not open or close the section: try the \
                    open-in-new-tab button. `chevron_side = Start` puts the chevron first, the \
                    tree / disclosure-list convention.".to_string())
                collapsible_demo_header()
                CodePanel(src = r##"Collapsible(
    header = Some(ui! {
        Stack(axis = StackAxis::Row, gap = StackGap::Sm) {
            Icon(data = WORKFLOW, size = 16.0)
            Stack {
                Typography(content = "Daily permit generation".into())
                Typography(content = "3 fields".into(), muted = true)
            }
        }
    }),
    trailing = Some(ui! {
        IconButton(icon = Some(EXTERNAL_LINK), on_click = open_in_tab, tone = tone::Neutral, variant = variant::Ghost)
    }),
    chevron_side = CollapsibleChevronSide::Start,
    value = open,
    on_change = on_change,
) { … }"##.to_string())
            }

            Section(title = "Snap (no animation)".to_string()) {
                P(content = "Sets transition = Snap — the body appears in one frame. Cheap, \
                    predictable, and the right call for reduced-motion users.".to_string())
                collapsible_demo_snap()
            }

            Section(title = "Plain sections".to_string()) {
                P(content = "appearance = Plain draws no card: no surface, border or rule, and \
                    the header and body sit flush with the column. For an inspector or a \
                    sidebar of folding sections.".to_string())
                collapsible_demo_plain()
            }

            Section(title = "Props".to_string()) {
                PropsTable(rows = vec![
                    Prop { name: "title",       ty: "Reactive<String>",      desc: "Header text. Static literal, Signal<String>, or rx!(...)." },
                    Prop { name: "header",      ty: "Option<Element>",       desc: "Custom header content in place of title (an icon, a name over a count). Inside the toggle." },
                    Prop { name: "trailing",    ty: "Option<Element>",       desc: "Element at the end of the header row, outside the toggle — its presses don't open or close the body (an IconButton)." },
                    Prop { name: "chevron_side", ty: "CollapsibleChevronSide", desc: "End (default) — chevron pushed to the end. Start — chevron first, the tree convention." },
                    Prop { name: "appearance",  ty: "CollapsibleAppearance", desc: "Card (default) — a bordered surface, header and body inset. Plain — a section flush with its column, no box." },
                    Prop { name: "value",       ty: "Signal<bool>",          desc: "Controlled open state. The host owns this — pass signal(false) for default-closed." },
                    Prop { name: "on_change",   ty: "Rc<dyn Fn(bool)>",      desc: "Fires on header click with the requested new state. Wire Rc::new(move |v| value.set(v)) for standard toggle." },
                    Prop { name: "transition",  ty: "CollapsibleTransition", desc: "Measured (default) — animates MaxHeight 0↔measured-content-height. Snap — instant." },
                    Prop { name: "duration_ms", ty: "u32",                   desc: "Open/close duration. Default 240; only meaningful with Measured. Keep near 240 to match baked chrome transitions." },
                    Prop { name: "children",    ty: "Vec<Element>",          desc: "Body contents. Always mounted; visibility flows through the transition strategy." },
                    Prop { name: "test_id", ty: "Option<&'static str>", desc: "Robot / E2E id on the header toggle (the pressable; not trailing)." },
                ])
            }

            Section(title = "Recipe".to_string()) {
                CodePanel(src = r##"let open = signal(false);
let on_change: Rc<dyn Fn(bool)> = Rc::new(move |v| open.set(v));

ui! {
    Collapsible(
        title = "Advanced settings".into(),
        value = open,
        on_change = on_change,
    ) {
        Stack(gap = StackGap::Md) {
            Field(label = Some("API key".into()), value = key, on_change = on_key)
            Switch(label = Some("Beta features".into()), value = beta, on_change = on_beta)
        }
    }
}"##.to_string())
            }

            Callout(label = "Controlled, like every disclosure here".to_string()) {
                P(content = "The host owns the open-state signal, so the same pattern that \
                    drives Tabs / Field / Switch applies: flip the signal from anywhere (an \
                    Expand-all button, a URL param) and the section follows. For a coordinated \
                    group where only one item opens at a time, reach for Accordion.".to_string())
            }
        }
    }])
}

fn collapsible_demo_measured() -> Element {
    let open = signal(false);
    let on_change: Rc<dyn Fn(bool)> = Rc::new(move |v| open.set(v));
    ui! {
        DemoSurface {
            Collapsible(
                title = "Measured — click to expand".to_string(),
                value = open,
                on_change = on_change,
                transition = CollapsibleTransition::Measured,
            ) {
                Stack(gap = StackGap::Sm) {
                    Typography(
                        content = "The body's natural height is measured via the framework's \
                            ViewHandle::on_layout (web ResizeObserver, iOS layoutSubviews, \
                            Android OnLayoutChangeListener). The animator tweens \
                            AnimProp::MaxHeight between 0 and that measured value.".to_string(),
                    )
                    Typography(
                        content = "Content changes re-measure automatically — the next toggle \
                            uses the new natural height. No fixed cap.".to_string(),
                        muted = true,
                    )
                }
            }
        }
    }
}

fn collapsible_demo_header() -> Element {
    let open = signal(false);
    let on_change: Rc<dyn Fn(bool)> = Rc::new(move |v| open.set(v));
    let opened = signal(0u32);
    let open_in_tab: Rc<dyn Fn()> = Rc::new(move || opened.set(opened.get() + 1));
    ui! {
        DemoSurface {
            Stack(gap = StackGap::Sm) {
                Collapsible(
                    header = Some(ui! {
                        Stack(axis = StackAxis::Row, gap = StackGap::Sm) {
                            Icon(data = icons_lucide::WORKFLOW, size = 16.0)
                            Stack {
                                Typography(content = "Daily permit generation".to_string())
                                Typography(content = "3 fields".to_string(), muted = true)
                            }
                        }
                    }),
                    trailing = Some(ui! {
                        IconButton(
                            icon = Some(icons_lucide::EXTERNAL_LINK),
                            on_click = open_in_tab,
                            tone = tone::Neutral,
                            variant = variant::Ghost,
                        )
                    }),
                    chevron_side = CollapsibleChevronSide::Start,
                    value = open,
                    on_change = on_change,
                ) {
                    Stack(gap = StackGap::Xs) {
                        Typography(content = "Permit number".to_string())
                        Typography(content = "Supervisor signature".to_string())
                        Typography(content = "Gas test reading".to_string())
                    }
                }
                Typography(
                    content = rx!(format!("Open-in-new-tab pressed {} times", opened.get())),
                    muted = true,
                )
            }
        }
    }
}

fn collapsible_demo_plain() -> Element {
    let details = signal(true);
    let history = signal(false);
    let on_details: Rc<dyn Fn(bool)> = Rc::new(move |v| details.set(v));
    let on_history: Rc<dyn Fn(bool)> = Rc::new(move |v| history.set(v));
    ui! {
        DemoSurface {
            Stack(gap = StackGap::Sm) {
                Collapsible(
                    title = "Details".to_string(),
                    value = details,
                    on_change = on_details,
                    appearance = CollapsibleAppearance::Plain,
                    test_id = Some("plain-details"),
                ) {
                    Typography(content = "Folder: /Users/nicho/Development/idealyst-native".to_string())
                }
                Collapsible(
                    title = "History".to_string(),
                    value = history,
                    on_change = on_history,
                    appearance = CollapsibleAppearance::Plain,
                ) {
                    Typography(content = "Started 2 hours ago".to_string())
                }
            }
        }
    }
}

fn collapsible_demo_snap() -> Element {
    let open = signal(false);
    let on_change: Rc<dyn Fn(bool)> = Rc::new(move |v| open.set(v));
    ui! {
        DemoSurface {
            Collapsible(
                title = "Snap — click to expand".to_string(),
                value = open,
                on_change = on_change,
                transition = CollapsibleTransition::Snap,
            ) {
                Stack(gap = StackGap::Sm) {
                    Typography(
                        content = "No animation — the body appears in one frame.".to_string(),
                    )
                }
            }
        }
    }
}

// =============================================================================
// Alert
// =============================================================================

pub fn alert() -> Element {
    body(vec![ui! {
        Stack(gap = StackGap::Xl) {
            Section(title = "Intents (soft)".to_string()) {
                P(content = "Tone drives the surface color and the leading icon; the soft \
                    variant tints a muted background, edged in the tone's border color.".to_string())
                DemoSurface {
                    Alert(title = "Info: cache refreshed".to_string(),  tone = tone::Info,    variant = variant::Soft)
                    Alert(title = "Success: saved 12 rows".to_string(), tone = tone::Success, variant = variant::Soft)
                    Alert(title = "Warning: quota at 80%".to_string(),  tone = tone::Warning, variant = variant::Soft)
                    Alert(title = "Danger: payment failed".to_string(), tone = tone::Danger,  variant = variant::Soft)
                }
            }

            Section(title = "Solid".to_string()) {
                P(content = "The filled variant carries the tone as a solid fill with inverted \
                    text — for the loudest, most urgent banners.".to_string())
                DemoSurface {
                    Alert(title = "Deploy complete".to_string(),          tone = tone::Success, variant = variant::Filled)
                    Alert(title = "Action required: verify email".to_string(), tone = tone::Warning, variant = variant::Filled)
                    Alert(title = "Outage: API unreachable".to_string(),  tone = tone::Danger,  variant = variant::Filled)
                }
            }

            Section(title = "With body & dismiss".to_string()) {
                P(content = "Pass a body for a second detail line, and close = \
                    AlertClose::Button(handler) to surface a close affordance in the top-right.".to_string())
                alert_dismissible_demo()
            }

            Section(title = "Props".to_string()) {
                PropsTable(rows = vec![
                    Prop { name: "title",      ty: "Reactive<String>",         desc: "Headline text." },
                    Prop { name: "body",       ty: "Reactive<Option<String>>", desc: "Optional second-line detail." },
                    Prop { name: "tone",       ty: "ToneRef",                  desc: "Semantic palette. Default: Info." },
                    Prop { name: "variant",    ty: "AlertVariant",             desc: "Filled / Soft / Outlined / Ghost. Default: Soft." },
                    Prop { name: "icon",       ty: "AlertIcon",                desc: "Auto (default, picked from the tone) / None / Custom(IconData)." },
                    Prop { name: "action",     ty: "Option<Element>",          desc: "Optional trailing action slot (e.g. a Retry button)." },
                    Prop { name: "close",      ty: "AlertClose",               desc: "None (default) / Button(handler) for the ✕ / Custom(element)." },
                ])
            }

            Callout(label = "Alert vs Toast".to_string()) {
                P(content = "Alert is in-flow — it pushes content and stays until dismissed. \
                    For transient, self-dismissing notifications stacked over the app, use \
                    Toast (the same tone × variant look by default, styled through its own \
                    ToastStyles, different lifecycle).".to_string())
            }
        }
    }])
}

fn alert_dismissible_demo() -> Element {
    let shown = signal(true);
    let on_dismiss: Rc<dyn Fn()> = Rc::new(move || shown.set(false));
    ui! {
        DemoSurface {
            if shown.get() {
                Alert(
                    title = "Storage almost full".to_string(),
                    body = Some("You're using 92% of your plan's quota. Upgrade or free up space.".to_string()),
                    tone = tone::Warning,
                    variant = variant::Soft,
                    close = AlertClose::Button(on_dismiss.clone()),
                )
            } else {
                P(content = "Dismissed. (Reload the page to bring it back.)".to_string())
            }
        }
    }
}

// =============================================================================
// Toast
// =============================================================================

pub fn toast() -> Element {
    // push_toast / push_toast_with enqueue onto a process-global queue; a
    // single ToastHost mounted anywhere renders them. We mount one here so
    // the demo is self-contained on this page.
    let push_success: Rc<dyn Fn()> =
        Rc::new(|| { push_toast("Saved successfully", tone::Success); });
    let push_danger: Rc<dyn Fn()> =
        Rc::new(|| { push_toast_with("Upload failed", tone::Danger, variant::Filled); });
    let push_inverse: Rc<dyn Fn()> = Rc::new(|| {
        Toast::new("Row archived")
            .tone(tone::Success)
            .variant(ToastVariant::Inverse)
            .action_button("Undo", || {})
            .push();
    });

    body(vec![ui! {
        Stack(gap = StackGap::Xl) {
            Section(title = "Live demo".to_string()) {
                P(content = "Toasts are pushed imperatively from anywhere and rendered by a \
                    single ToastHost mounted near the app root (one is mounted on this page). \
                    Each fades in, shows for a few seconds, then animates out and removes \
                    itself.".to_string())
                DemoSurface {
                    Stack(axis = StackAxis::Row, wrap = true, gap = StackGap::Sm) {
                        Button(
                            label = "Push success".to_string(),
                            on_click = push_success,
                            tone = tone::Success,
                            variant = variant::Soft,
                        )
                        Button(
                            label = "Push error".to_string(),
                            on_click = push_danger,
                            tone = tone::Danger,
                            variant = variant::Filled,
                        )
                        Button(
                            label = "Push inverse".to_string(),
                            on_click = push_inverse,
                            variant = variant::Outlined,
                        )
                    }
                    // The host: a non-modal, touch-passthrough overlay anchored
                    // to a viewport region. Mount once per app, not per call
                    // site — here it's page-local for the demo.
                    ToastHost(placement = ToastPlacement::BottomLeft)
                }
            }

            Section(title = "Pushing & dismissing".to_string()) {
                P(content = "The queue is process-global, so push_toast works from event \
                    handlers, async completions — anywhere, no component scope required. The \
                    returned id lets you close a toast early.".to_string())
                CodePanel(src = r##"// Mount the host once, near the app root:
ui! { ToastHost(placement = ToastPlacement::BottomLeft) }

// Push from anywhere — returns the toast's id:
let id = idea_ui::push_toast("Saved!", tone::Success);
idea_ui::push_toast_with("Upload failed", tone::Danger, variant::Filled);

// Close one early:
idea_ui::dismiss_toast(id);"##.to_string())
            }

            Section(title = "Props (ToastHost)".to_string()) {
                PropsTable(rows = vec![
                    Prop { name: "placement", ty: "ToastPlacement", desc: "One of nine viewport regions (TopLeft…BottomRight). Default BottomLeft." },
                    Prop { name: "edge_gap", ty: "f32", desc: "Gap (px) from the hugged viewport edge(s). Default 16." },
                    Prop { name: "variant", ty: "Option<ToastVariant>", desc: "Variant of every standard toast that names none (Some(ToastVariant::Inverse) for the snackbar look). A toast's own variant wins. Default None: the axis default, Soft." },
                    Prop { name: "render", ty: "Option<ToastRender>", desc: "Draws every standard toast from its ToastSpec instead of StandardToast. push_toast_node toasts skip it." },
                ])
            }

            Section(title = "Looks, styles and your own renderer".to_string()) {
                P(content = "A standard toast is drawn by StandardToast through ToastStyles' own \
                    slots — banner, main, icon, text, title, body, action, action_label, close, \
                    glyph — on the same tone × variant axes as Alert, so its default look is an \
                    Alert's. Restyling ToastStyles changes toasts without touching inline \
                    Alerts. ToastVariant::Inverse is the snackbar look: a near-black surface \
                    (the theme's text colour), light text, the tone's colour on the icon alone. \
                    action_button draws a text button readable on every variant.".to_string())
                CodePanel(src = r##"// Every toast that names no variant, app-wide:
ui! { ToastHost(variant = Some(ToastVariant::Inverse)) }
// …or at boot: ToastStyles::set_default(ToastVariant::Inverse);

// Restyle a toast slot without touching Alerts:
ToastStyles::restyle(|s| {
    s.title().base(|_| StyleRules { font_weight: Some(FontWeight::Bold), ..Default::default() });
});

// Draw every standard toast your own way (call sites unchanged):
ui! {
    ToastHost(render = |toast: ToastSpec| ui! {
        MySnackbar(message = toast.message.clone(), on_close = move || toast.dismiss())
    })
}"##.to_string())
            }

            Callout(label = "Toast and Alert".to_string()) {
                P(content = "Every toast, standard or pushed with push_toast_node, sits on \
                    ToastStyles' surface slot: an opaque, shadowed layer. Alert is in-flow and \
                    persistent, Toast is overlaid and transient.".to_string())
            }
        }
    }])
}
