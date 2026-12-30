//! Per-primitive create/update functions. Each module owns one
//! primitive end-to-end: the create call, any update call,
//! the `Ops` impl for refs (where applicable), and the
//! `make_*_handle` method.
//!
//! Functions take `&mut WebBackend` rather than being inherent
//! methods so each module is a flat file with no `impl WebBackend`
//! ceremony around its bodies. The thin `*_impl` delegation methods
//! in `lib.rs` call into them.

// Element-lifetime listeners — the element owns the listener and its
// closure is dropped when the element's subtree is released
// (`Host::release_subtree`) — are
// `crate::glue_dom::listen_for_element_lifetime` — never a backend-owned
// `Vec`, which would pin every closure for the life of the process (a
// virtualized list re-slicing as it scrolls would leak several per cell
// per slice). Listeners on `window` / `document` outlive
// every element and need an explicit removal path instead — a
// `web_glue::dom::Listener` held by their owner (see `touch::WINDOW_NET`
// and `keyboard`).

pub(crate) mod activity_indicator;
pub(crate) mod button;
pub(crate) mod graphics;
pub(crate) mod icon;
pub(crate) mod image;
pub(crate) mod link;
pub(crate) mod portal;
pub(crate) mod presence;
pub(crate) mod pressable;
pub(crate) mod scroll_view;
pub(crate) mod slider;
pub(crate) mod text;
pub(crate) mod text_area;
pub(crate) mod focus_retention;
pub(crate) mod hover;
pub(crate) mod focus;
pub(crate) mod focusable;
pub(crate) mod keyboard;
pub(crate) mod app_pointer;
pub(crate) mod hit_slop;
pub(crate) mod file_drop;
pub(crate) mod paste;
pub(crate) mod text_input;
pub(crate) mod touch;
pub(crate) mod toggle;
pub(crate) mod wheel;
pub(crate) mod view;
pub(crate) mod virtual_grid;
pub(crate) mod virtualizer;
