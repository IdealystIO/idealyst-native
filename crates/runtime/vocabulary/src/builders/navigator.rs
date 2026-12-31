//! Navigator builders: `swap_navigator()`, `stack_navigator()`,
//! `navigator_outlet()` (the SDK `SwapNavigator`/`StackNavigator` fluent
//! builders wrap the first two).
//!
//! Screens register with a typed [`Route<P>`] + a render closure
//! returning a scene `Element`; the author layout is a plain closure
//! (no context parameter — read [`SwapNav`](crate::prims::SwapNav) /
//! [`StackNav`](crate::prims::StackNav) via `runtime_world::inject`, and
//! splat [`navigator_outlet`] exactly once where the active screen
//! renders).

use std::any::Any;
use std::collections::HashMap;
use std::rc::Rc;

use runtime_shared::accessibility::AccessibilityProps;
use runtime_shared::primitives::navigator::{Route, RouteParams, StackHeaderState};
use runtime_scene::{item, Element};

use crate::prims::{
    DefaultDetail, MountPolicy, NavConfig, NavHandle, NavScreenEntry, NavigatorOutletPrim, Presentation, PrimCell, Screen,
    ScreenBehavior, StackNavigatorPrim, StackRetention, SwapNavigatorPrim,
};
use crate::style_attach::IntoStyleProp;

/// Start a `swap_navigator` whose initial (selected) screen is `initial`.
pub fn swap_navigator(initial: &Route<()>) -> SwapNavigatorBuilder {
    SwapNavigatorBuilder {
        prim: SwapNavigatorPrim {
            config: NavConfig {
                initial: initial.name(),
                initial_path: initial.path(),
                screens: HashMap::new(),
            },
            layout: None,
            mount_policy: MountPolicy::default(),
            select_args: HashMap::new(),
            style: None,
            a11y: AccessibilityProps::default(),
            on_handle: None,
            nav_label: None,
            back_history: false,
            scroll_restoration: true,
        },
    }
}

pub struct SwapNavigatorBuilder {
    prim: SwapNavigatorPrim,
}

impl SwapNavigatorBuilder {
    /// Register a screen: its route and the closure building it from
    /// typed params. The closure may return a bare `Element` or a
    /// [`Screen`] carrying SDK-defined options (`Into<Screen>`).
    pub fn screen<P, R, F>(mut self, route: Route<P>, render: F) -> Self
    where
        P: RouteParams + 'static,
        R: Into<Screen> + 'static,
        F: Fn(P) -> R + 'static,
    {
        let (entry, select) = screen_entry(&route, render);
        self.prim.config.insert_screen(route.name(), entry);
        self.prim.select_args.insert(route.name(), select);
        self
    }

    /// Set the author layout — owns the chrome tree, splats
    /// [`navigator_outlet`] where the active screen renders, reads
    /// `inject::<SwapNav>()` for state + `on_select`.
    ///
    /// The layout builds before any screen, and screens build in the
    /// outlet's context: a screen injects what the layout provides
    /// around the outlet, and `SwapNav` itself.
    pub fn layout(mut self, f: impl Fn() -> Element + 'static) -> Self {
        self.prim.layout = Some(Rc::new(f));
        self
    }

    /// Screen mount lifecycle — see [`MountPolicy`].
    pub fn mount_policy(mut self, policy: MountPolicy) -> Self {
        self.prim.mount_policy = policy;
        self
    }

    /// Keep a back history (default off): each selection remembers the
    /// screen it left, and Back returns to it — Android's Back button and
    /// gesture (before the app's `on_back` handlers), Cmd+[ on macOS,
    /// Alt+Left on Windows and Linux, the Browser Back key and a mouse's
    /// back button on those desktops, and `NavHandle::pop`. With nothing
    /// to return to, Back passes on as before. On web the browser's own
    /// Back already walks the selections (URL sync pushes an entry per
    /// selection) and the history follows it. Leave it off for tabs: Back
    /// should not walk through every tab tapped.
    pub fn back_history(mut self, keep: bool) -> Self {
        self.prim.back_history = keep;
        self
    }

    /// Whether this navigator moves the scroll surface around its outlet
    /// (default on). Moving to a new screen scrolls it to the top; going
    /// back, or returning to a screen kept mounted, restores the offset it
    /// was left at. The surface is the nearest `scroll_view` around the
    /// outlet, else the outlet itself. Turn it off when the screens keep
    /// their own position on purpose (a chat view pinned to its newest
    /// message, a feed).
    pub fn scroll_restoration(mut self, on: bool) -> Self {
        self.prim.scroll_restoration = on;
        self
    }

    pub fn style(mut self, style: impl IntoStyleProp) -> Self {
        self.prim.style = Some(style.into_style_prop());
        self
    }

    pub fn a11y(mut self, a11y: AccessibilityProps) -> Self {
        self.prim.a11y = a11y;
        self
    }

    /// Receive the imperative [`NavHandle`] at mount.
    pub fn on_handle(mut self, fill: impl FnOnce(NavHandle) + 'static) -> Self {
        self.prim.on_handle = Some(Box::new(fill));
        self
    }

    /// Presentation label for introspection (`NavSnapshot::type_name`);
    /// defaults to the builder name `"swap_navigator"`. The SDK sets its
    /// presentation type name.
    pub fn nav_label(mut self, label: &'static str) -> Self {
        self.prim.nav_label = Some(label);
        self
    }

    pub fn build(self) -> Element {
        item(PrimCell::new(self.prim), Vec::new())
    }
}

/// Start a `stack_navigator` whose root screen is `initial`.
pub fn stack_navigator(initial: &Route<()>) -> StackNavigatorBuilder {
    StackNavigatorBuilder {
        prim: StackNavigatorPrim {
            config: NavConfig {
                initial: initial.name(),
                initial_path: initial.path(),
                screens: HashMap::new(),
            },
            layout: None,
            retention: StackRetention::default(),
            screen_behavior: None,
            presentations: HashMap::new(),
            screen_header: None,
            default_detail: None,
            style: None,
            a11y: AccessibilityProps::default(),
            on_handle: None,
            nav_label: None,
            scroll_restoration: true,
        },
    }
}

pub struct StackNavigatorBuilder {
    prim: StackNavigatorPrim,
}

impl StackNavigatorBuilder {
    /// Register a screen: its route and the closure building it from
    /// typed params. The closure may return a bare `Element` or a
    /// [`Screen`] carrying per-screen header options (`Into<Screen>` —
    /// the stack SDK's `StackScreenExt` setters produce the latter).
    pub fn screen<P, R, F>(mut self, route: Route<P>, render: F) -> Self
    where
        P: RouteParams + 'static,
        R: Into<Screen> + 'static,
        F: Fn(P) -> R + 'static,
    {
        let (entry, _select) = screen_entry(&route, render);
        self.prim.config.insert_screen(route.name(), entry);
        self
    }

    /// Set the author layout (reads `inject::<StackNav>()`). Screens
    /// build in the outlet's context, so they inject what the layout
    /// provides around it, and `StackNav` (see
    /// [`SwapNavigatorBuilder::layout`]).
    pub fn layout(mut self, f: impl Fn() -> Element + 'static) -> Self {
        self.prim.layout = Some(Rc::new(f));
        self
    }

    /// Covered-screen lifecycle — see [`StackRetention`].
    pub fn retention(mut self, r: StackRetention) -> Self {
        self.prim.retention = r;
        self
    }

    /// Whether this navigator moves the scroll surface around its outlet
    /// (default on): a push or replace starts the new screen at its top,
    /// and a pop restores the offset the revealed screen was left at. See
    /// [`SwapNavigatorBuilder::scroll_restoration`].
    pub fn scroll_restoration(mut self, on: bool) -> Self {
        self.prim.scroll_restoration = on;
        self
    }

    /// How `route` is drawn: pushed, or over the screen beneath by a
    /// [`Presenter`](crate::prims::Presenter). See [`Presentation`]. The
    /// route must also be registered with [`screen`](Self::screen).
    pub fn present<P: RouteParams>(mut self, route: Route<P>, presentation: Presentation) -> Self {
        self.prim.presentations.insert(route.name(), presentation);
        self
    }

    /// Show `default` beside its list while nothing else is open there, on a
    /// window wide enough for a non-modal presenter. See [`DefaultDetail`].
    /// A second call replaces the first.
    ///
    /// The route needs its [`screen`](Self::screen) and a
    /// [`present`](Self::present) with a presenter that isn't modal at some
    /// width: a modal default would open by itself and couldn't be closed.
    /// Without them this panics in debug builds and is ignored in release
    /// ones.
    pub fn default_detail(mut self, default: DefaultDetail) -> Self {
        self.prim.default_detail = Some(default);
        self
    }

    /// How to read a header (title, buttons) out of a screen's SDK-defined
    /// options, for [`Presented::header`](crate::prims::Presented::header).
    pub fn screen_header(mut self, f: impl Fn(&dyn Any) -> StackHeaderState + 'static) -> Self {
        self.prim.screen_header = Some(Rc::new(f));
        self
    }

    /// How to read a [`ScreenBehavior`] (back lock, full-screen) out of a
    /// screen's SDK-defined options. Screens without options get the
    /// default.
    pub fn screen_behavior(mut self, f: impl Fn(&dyn Any) -> ScreenBehavior + 'static) -> Self {
        self.prim.screen_behavior = Some(Rc::new(f));
        self
    }

    pub fn style(mut self, style: impl IntoStyleProp) -> Self {
        self.prim.style = Some(style.into_style_prop());
        self
    }

    pub fn a11y(mut self, a11y: AccessibilityProps) -> Self {
        self.prim.a11y = a11y;
        self
    }

    /// Receive the imperative [`NavHandle`] at mount.
    pub fn on_handle(mut self, fill: impl FnOnce(NavHandle) + 'static) -> Self {
        self.prim.on_handle = Some(Box::new(fill));
        self
    }

    /// Presentation label for introspection — see
    /// [`SwapNavigatorBuilder::nav_label`].
    pub fn nav_label(mut self, label: &'static str) -> Self {
        self.prim.nav_label = Some(label);
        self
    }

    pub fn build(mut self) -> Element {
        if let Some(default) = &self.prim.default_detail {
            let route = default.route;
            let problem = if !self.prim.config.screens.contains_key(route) {
                Some("has no `.screen(..)`")
            } else {
                match self.prim.presentations.get(route) {
                    None => Some("has no `.present(..)`"),
                    Some(p) if !has_non_modal_presenter(p) => Some("has no presenter that isn't modal at any width"),
                    Some(_) => None,
                }
            };
            if let Some(problem) = problem {
                debug_assert!(false, "stack_navigator: `.default_detail(..)` names the route `{route}`, which {problem}");
                self.prim.default_detail = None;
            }
        }
        #[cfg(debug_assertions)]
        for route in self.prim.presentations.keys() {
            assert!(
                self.prim.config.screens.contains_key(route),
                "stack_navigator: `.present(..)` names the route `{route}`, which has no `.screen(..)`"
            );
        }
        item(PrimCell::new(self.prim), Vec::new())
    }
}

/// Whether `presentation` draws with a presenter that isn't modal at any
/// width.
fn has_non_modal_presenter(presentation: &Presentation) -> bool {
    use runtime_shared::Breakpoint::{Lg, Md, Sm, Xl, Xs};
    [Xs, Sm, Md, Lg, Xl].into_iter().any(|bp| presentation.presenter_at(Some(bp)).is_some_and(|p| !p.is_modal()))
}

/// Start a `navigator_outlet` — the placeholder an author layout splats
/// (exactly once) to mark where the enclosing navigator's active screen
/// renders. Style-less outlets default to a bounded, fillable flex
/// region (`outlet_fill_rules`); a `.style(...)` replaces that default.
pub fn navigator_outlet() -> NavigatorOutletBuilder {
    NavigatorOutletBuilder {
        prim: NavigatorOutletPrim {
            style: None,
            a11y: AccessibilityProps::default(),
            surface: None,
        },
    }
}

pub struct NavigatorOutletBuilder {
    prim: NavigatorOutletPrim,
}

impl NavigatorOutletBuilder {
    pub fn style(mut self, style: impl IntoStyleProp) -> Self {
        self.prim.style = Some(style.into_style_prop());
        self
    }

    pub fn a11y(mut self, a11y: AccessibilityProps) -> Self {
        self.prim.a11y = a11y;
        self
    }

    /// See [`NavigatorOutletPrim::surface`].
    pub(crate) fn surface(mut self, surface: Rc<dyn Any>) -> Self {
        self.prim.surface = Some(surface);
        self
    }

    pub fn build(self) -> Element {
        item(PrimCell::new(self.prim), Vec::new())
    }
}

/// Shared screen-registration lowering: the type-erased builder (params
/// downcast — mirrors the SDK builders' panic contract; `Into<Screen>`
/// carries per-screen options), the segment→params reconstructor, and
/// the bare-name select recipe (url from the route pattern + params
/// from an empty segment map — `Some` only when `P` is constructible
/// without path segments).
fn screen_entry<P, R, F>(
    route: &Route<P>,
    render: F,
) -> (NavScreenEntry, crate::prims::SelectArgs)
where
    P: RouteParams + 'static,
    R: Into<Screen> + 'static,
    F: Fn(P) -> R + 'static,
{
    let route_path = route.path();
    let build: Rc<dyn Fn(Box<dyn Any>) -> Screen> = Rc::new(move |any_params: Box<dyn Any>| {
        let typed: Box<P> = any_params
            .downcast::<P>()
            .expect("navigator: route params type mismatch");
        render(*typed).into()
    });
    let from_segments = Rc::new(
        |segs: &HashMap<String, String>| -> Option<Box<dyn Any>> {
            P::from_segments(segs).map(|p| Box::new(p) as Box<dyn Any>)
        },
    );
    let select: crate::prims::SelectArgs = Rc::new(move || {
        P::from_segments(&HashMap::new())
            .map(|params| (params.to_path(route_path), Box::new(params) as Box<dyn Any>))
    });
    (
        NavScreenEntry { path: route_path, build, from_segments, order: 0 },
        select,
    )
}
