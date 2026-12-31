//! What the site hands down to the page that is open and the components in it.

use std::cell::RefCell;
use std::rc::Rc;

use idealyst::{inject, signal, Ref, ScrollViewHandle, Signal, ViewHandle};

use crate::figure::FigureState;
use crate::index::{Entry, Index};

/// The site around every page.
#[derive(Clone)]
pub(crate) struct SiteCx {
    pub index: Rc<Index>,
    pub searching: Signal<bool>,
    pub scroll: ScrollCx,
}

/// The one scroller pages are shown in. The contents list and a figure work
/// out what is on screen from it.
#[derive(Clone, Copy)]
pub(crate) struct ScrollCx {
    pub y: Signal<f32>,
    pub scroller: Ref<ScrollViewHandle>,
    /// The scroller's own frame.
    pub window: Ref<ViewHandle>,
    pub content: Ref<ViewHandle>,
}

impl ScrollCx {
    pub fn new() -> Self {
        Self { y: signal(0.0), scroller: Ref::new(), window: Ref::new(), content: Ref::new() }
    }
}

/// The open page.
#[derive(Clone)]
pub(crate) struct PageCx {
    pub entry: Entry,
    /// Each section's top, in order.
    pub sections: Rc<RefCell<Vec<Ref<ViewHandle>>>>,
    /// The state of a figure whose drawing has been built and whose frame has
    /// not. A component's children are built before it is, so the drawing asks
    /// for this first and the frame takes it (`figure`).
    pub figure: Rc<RefCell<Option<FigureState>>>,
}

impl PageCx {
    pub fn new(entry: Entry) -> Self {
        Self { entry, sections: Rc::default(), figure: Rc::default() }
    }
}

pub(crate) fn site() -> SiteCx {
    inject::<SiteCx>().expect("docs components are placed in a page of docs_kit::site")
}

/// The open page. `None` on the home page.
pub(crate) fn page() -> Option<PageCx> {
    inject::<PageCx>()
}
