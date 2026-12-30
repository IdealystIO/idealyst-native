//! What a modal portal shuts out. Its overlay is one more child of the
//! window's decor view, so without this Tab walks on into the page behind
//! it and TalkBack reads it: taking focus and covering the screen stop
//! neither.
//!
//! `imp::primitives::overlay::sync_confinement` applies the answer: each
//! child below the topmost shown modal overlay leaves the accessibility
//! tree and blocks focus to its descendants. What sits above that overlay
//! (a popover or a toast opened over the modal) stays reachable.
//!
//! Un-gated so the tests run on the host.

/// `ViewGroup.FOCUS_BLOCK_DESCENDANTS`.
pub(crate) const FOCUS_BLOCK_DESCENDANTS: i32 = 0x0006_0000;

/// How many of the window's layers, bottom first, are shut out. `modal`
/// says for each whether it is a shown portal that traps focus.
pub(crate) fn confined_below(modal: &[bool]) -> usize {
    modal.iter().rposition(|&m| m).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    const OVERLAY_RS: &str = include_str!("imp/primitives/overlay.rs");

    /// Regression (#4331): Tab and the accessibility tree reached the list
    /// behind a modal or drawer. Everything under the topmost modal is shut
    /// out, and what was opened over it is not.
    #[test]
    fn regression_4331_a_modal_shuts_out_what_is_under_it() {
        // app content, a toast host, the modal, a popover opened inside it
        assert_eq!(confined_below(&[false, false, true, false]), 2);
        // a second modal over the first shuts the first out too
        assert_eq!(confined_below(&[false, true, true]), 2);
        // the upper one closed or hidden: the lower one is reachable again
        assert_eq!(confined_below(&[false, true, false]), 1);
        assert_eq!(confined_below(&[false, false]), 0, "no modal shuts nothing out");
        assert_eq!(confined_below(&[]), 0);
    }

    /// The JNI half builds only for Android, so this pins that it writes
    /// both halves and runs on every change to what traps focus.
    #[test]
    fn regression_4331_every_change_to_a_portal_resyncs_what_it_shuts_out() {
        let body = |name: &str| {
            let at = OVERLAY_RS.find(&format!("fn {name}(")).unwrap_or_else(|| panic!("no fn {name}"));
            let rest = &OVERLAY_RS[at..];
            &rest[..rest.find("\n}\n").unwrap_or(rest.len())]
        };
        for name in ["create_overlay_portal", "create_anchored_portal", "set_hidden", "update_trap_focus", "release"] {
            assert!(body(name).contains("sync_confinement(b)"), "{name} leaves the confinement stale");
        }
        let sync = body("sync_confinement");
        for call in ["confined_below(", "\"setImportantForAccessibility\"", "\"setDescendantFocusability\""] {
            assert!(OVERLAY_RS.contains(call), "missing {call}");
        }
        assert!(sync.contains("confined_below("), "{sync}");
    }
}
