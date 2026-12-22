//! Viewport units (`vw`, `vh`, `vmin`, `vmax`, `dvh`, `svh`, `lvh`) on
//! backends that have none of their own.
//!
//! A CSS backend (web, SSR, email) lowers `Length::Vh(50.0)` to `50vh`
//! and the browser keeps it current. Every other backend (iOS, Android,
//! macOS, GTK, Win32, the GPU engine, terminal, CPU) lays out in points,
//! so the style layer turns each viewport unit into `Px` before
//! `StyleOps::apply_style`, against the world's viewport
//! ([`crate::viewport::viewport_ctx`]), and re-applies when that viewport
//! changes. Every backend already feeds the ctx from its window or root
//! view on resize and rotation (see `crate::viewport`'s per-backend
//! list), so one resolver here keeps all of them uniform (§7): a backend
//! never sees a viewport unit unless it says it resolves them itself
//! (`StyleOps::resolves_viewport_units_itself`).
//!
//! `dvh`, `svh` and `lvh` resolve to the same height as `vh` here: a
//! native window reports one height, already net of any browser-style
//! collapsing toolbar, so the three CSS heights coincide.

use std::cell::RefCell;
use std::rc::Rc;

use runtime_shared::{StyleRules, ViewportSize};
use runtime_world::{untrack, Signal};

/// What [`resolve`] needs, captured once per attach: whether the backend
/// keeps viewport units itself. The world's viewport is looked up only
/// for rules that carry a viewport unit, so the common node pays no
/// world-context lookup.
#[derive(Clone, Copy)]
pub(crate) struct ViewportHost {
    resolves_itself: bool,
}

impl ViewportHost {
    pub(crate) fn of<H: crate::caps::StyleOps>(backend: &RefCell<H>) -> Self {
        ViewportHost { resolves_itself: backend.borrow().resolves_viewport_units_itself() }
    }

    /// Whether `rules` must be resolved (and followed) on this backend.
    /// Untracked: a token's value is read to see whether it is a viewport
    /// unit, and that read must not subscribe the caller (a token change
    /// reaches styles through the theme version, never per token).
    pub(crate) fn needs(&self, rules: &StyleRules) -> bool {
        !self.resolves_itself && untrack(|| rules.has_viewport_units())
    }
}

fn size_signal() -> Signal<ViewportSize> {
    crate::viewport::viewport_ctx().size_signal()
}

/// `rules` with every viewport unit in `Px` for `host`: the same `Rc`
/// when there is none or the backend keeps them. Reads the viewport
/// TRACKED: a style effect calling it re-runs when the window resizes or
/// rotates.
pub(crate) fn resolve(rules: Rc<StyleRules>, host: ViewportHost) -> Rc<StyleRules> {
    if !host.needs(&rules) {
        return rules;
    }
    let size = size_signal().get();
    Rc::new(rules.resolve_viewport_units(size.width, size.height))
}

/// [`resolve`] without subscribing the running effect: for applies the
/// node's own effect or the theme cohort re-runs.
pub(crate) fn resolve_untracked(rules: Rc<StyleRules>, host: ViewportHost) -> Rc<StyleRules> {
    if !host.needs(&rules) {
        return rules;
    }
    untrack(|| resolve(rules, host))
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use runtime_scene::Host;
    use runtime_shared::accessibility::AccessibilityProps;
    use runtime_shared::{Length, StyleApplication, StyleRules, StyleSheet, Tokenized, ViewportSize};
    use runtime_world::{collect_owned, World};

    use crate::style_attach::attach_style;
    use crate::StyleProp;

    /// A backend with no viewport units of its own (every native one and
    /// the GPU engine), recording each rule set it is handed.
    #[derive(Default)]
    struct PointHost {
        css: bool,
        applied: Vec<Rc<StyleRules>>,
    }
    impl Host for PointHost {
        type Node = u32;
        fn insert(&mut self, _p: &mut u32, _c: u32) {}
        fn insert_at(&mut self, _p: &mut u32, _c: u32, _i: usize) {}
        fn remove_child(&mut self, _p: &u32, _c: &u32) {}
        fn clear_children(&mut self, _n: &u32) {}
        fn create_anchor(&mut self) -> u32 {
            0
        }
        fn supports_splice(&self) -> bool {
            true
        }
    }
    impl crate::caps::ViewOps for PointHost {
        fn create_view(&mut self, _a11y: &AccessibilityProps) -> u32 {
            0
        }
    }
    impl crate::caps::DocumentOps for PointHost {}
    impl crate::caps::AssetOps for PointHost {}
    impl crate::caps::AppEnvOps for PointHost {}
    impl crate::caps::StyleOps for PointHost {
        fn apply_style(&mut self, _node: &u32, style: &Rc<StyleRules>) {
            self.applied.push(style.clone());
        }
        fn resolves_viewport_units_itself(&self) -> bool {
            self.css
        }
    }

    fn len(l: Length) -> Option<Tokenized<Length>> {
        Some(Tokenized::Literal(l))
    }

    fn hero() -> StyleRules {
        StyleRules { min_height: len(Length::Vh(100.0)), width: len(Length::Vw(50.0)), ..Default::default() }
    }

    fn resize(world: &World, w: f32, h: f32) {
        world.enter(|| crate::viewport::viewport_ctx().set(ViewportSize::new(w, h)));
        world.flush();
    }

    fn last(backend: &Rc<RefCell<PointHost>>) -> (Option<Length>, Option<Length>) {
        let b = backend.borrow();
        let r = b.applied.last().expect("a style was applied");
        (r.min_height.as_ref().map(|t| *t.value()), r.width.as_ref().map(|t| *t.value()))
    }

    /// Mount `style` on a fresh point backend at 1200 × 800, then rotate
    /// to 800 × 1200. Returns what the backend got at each size.
    fn mount_and_rotate(style: impl FnOnce() -> StyleProp) -> [(Option<Length>, Option<Length>); 2] {
        let world = World::new();
        resize(&world, 1200.0, 800.0);
        let backend = Rc::new(RefCell::new(PointHost::default()));
        let _owned = world.enter(|| {
            collect_owned(|| {
                attach_style(&backend, &0, style());
            })
        });
        world.flush();
        let before = last(&backend);
        resize(&world, 800.0, 1200.0);
        [before, last(&backend)]
    }

    /// #3866: `100vh` / `50vw` on a backend with no viewport units arrive
    /// as points against the window, and re-resolve when it rotates. Run
    /// through each attach path a native backend takes: raw rules, a
    /// static sheet, a responsive sheet and a reactive sheet. The native
    /// backends themselves (iOS, Android, macOS, GTK, Win32, GPU) only
    /// ever see `Px` from this layer, so this host stands in for each of
    /// them; no simulator runs here.
    #[test]
    fn regression_viewport_units_resolve_and_follow_rotation_3866() {
        let want = [
            (Some(Length::Px(800.0)), Some(Length::Px(600.0))),
            (Some(Length::Px(1200.0)), Some(Length::Px(400.0))),
        ];
        assert_eq!(mount_and_rotate(|| StyleProp::Static(Rc::new(hero()))), want, "raw rules");

        let sheet = Rc::new(StyleSheet::new(|_vs| hero()));
        let s = sheet.clone();
        assert_eq!(
            mount_and_rotate(move || StyleProp::Sheet(Box::new(StyleApplication::new(s)))),
            want,
            "static sheet"
        );

        let responsive = Rc::new(StyleSheet::new(|_vs| hero()).variant("__bp_xl", "on", |_vs| StyleRules {
            width: len(Length::Vw(25.0)),
            ..Default::default()
        }));
        let r = responsive.clone();
        assert_eq!(
            mount_and_rotate(move || StyleProp::Sheet(Box::new(StyleApplication::new(r)))),
            want,
            "a sheet with a breakpoint block, below it at both sizes"
        );

        let d = sheet.clone();
        assert_eq!(
            mount_and_rotate(move || {
                StyleProp::SheetDynamic(Box::new(move || StyleApplication::new(d.clone())))
            }),
            want,
            "reactive sheet"
        );
    }

    /// A CSS backend keeps the units: the browser follows the window, so
    /// the style layer neither resolves nor re-applies.
    #[test]
    fn a_css_backend_gets_viewport_units_untouched() {
        let world = World::new();
        resize(&world, 1200.0, 800.0);
        let backend = Rc::new(RefCell::new(PointHost { css: true, ..Default::default() }));
        let _owned = world.enter(|| {
            collect_owned(|| {
                attach_style(&backend, &0, StyleProp::Static(Rc::new(hero())));
            })
        });
        world.flush();
        resize(&world, 800.0, 1200.0);
        let b = backend.borrow();
        assert_eq!(b.applied.len(), 1, "no re-apply on resize");
        assert_eq!(b.applied[0].min_height, len(Length::Vh(100.0)));
    }

    /// Rules without viewport units stay off the viewport: a resize
    /// re-applies nothing.
    #[test]
    fn rules_without_viewport_units_do_not_follow_the_viewport() {
        let world = World::new();
        resize(&world, 1200.0, 800.0);
        let backend = Rc::new(RefCell::new(PointHost::default()));
        let rules = StyleRules { width: len(Length::Px(10.0)), ..Default::default() };
        let _owned = world.enter(|| {
            collect_owned(|| {
                attach_style(&backend, &0, StyleProp::Static(Rc::new(rules)));
            })
        });
        world.flush();
        resize(&world, 800.0, 1200.0);
        assert_eq!(backend.borrow().applied.len(), 1);
    }
}
