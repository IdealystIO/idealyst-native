//! `code_block` on the GPU backend (`render-wgpu`), mounted through
//! `codeblock::register` the way the GPU docs app boots.
//!
//! Regression: the GPU registry fell through to the portable `<pre>`/span
//! handler. `create_element("pre")` is a plain view on this backend and
//! views are flex columns, so every token of a docs code panel stacked on
//! its own line. With the `gpu` feature the block is one styled-text
//! node in a horizontal scroll view.
//!
//! Run with: `cargo test -p codeblock --features gpu --test gpu_single_node`

#![cfg(feature = "gpu")]

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

use codeblock::code_block;
use render_wgpu::{newcore, NativeSkin, NodeKind, WgpuNode};
use runtime_shared::scheduling::{install_scheduler, ScheduleHandle, Scheduler};
use runtime_shared::{Color, ColorScheme, Platform, ScrollAxis};
use runtime_vocabulary::glue::IntoElement;

thread_local! {
    static MICROTASKS: RefCell<VecDeque<Box<dyn FnOnce() + 'static>>> = RefCell::new(VecDeque::new());
}

/// Queues microtasks for `drain`; nothing here needs timers or frames.
struct TestScheduler;

struct InertHandle;
impl ScheduleHandle for InertHandle {
    fn cancel(&mut self) {}
}

// SAFETY: zero-sized; all live state is thread-local.
unsafe impl Send for TestScheduler {}
unsafe impl Sync for TestScheduler {}

impl Scheduler for TestScheduler {
    fn schedule_microtask(&self, f: Box<dyn FnOnce() + 'static>) {
        MICROTASKS.with(|q| q.borrow_mut().push_back(f));
    }
    fn after_animation_frame(&self, _f: Box<dyn FnOnce() + 'static>) -> Box<dyn ScheduleHandle> {
        Box::new(InertHandle)
    }
    fn after_ms(&self, _delay_ms: i32, _f: Box<dyn FnOnce() + 'static>) -> Box<dyn ScheduleHandle> {
        Box::new(InertHandle)
    }
    fn raf_loop(&self, _f: Box<dyn FnMut() + 'static>) -> Box<dyn ScheduleHandle> {
        Box::new(InertHandle)
    }
    fn drain_buffered_microtasks(&self) {
        while let Some(f) = MICROTASKS.with(|q| q.borrow_mut().pop_front()) {
            f();
        }
    }
}

fn nodes(node: &WgpuNode, out: &mut Vec<WgpuNode>) {
    out.push(node.clone());
    let children = node.borrow().children.clone();
    for child in &children {
        nodes(child, out);
    }
}

#[test]
fn regression_gpu_code_block_stacked_one_token_per_line() {
    install_scheduler(Box::new(TestScheduler));
    let host = render_wgpu::Host::new(Rc::new(NativeSkin::new(Platform::MacOs)), ColorScheme::Light);
    let spans = vec![
        ("let ".to_string(), Color("#00f".into())),
        ("x".to_string(), Color("#000".into())),
        (" = 1;\nx".to_string(), Color("#0a0".into())),
    ];
    let app = newcore::start(host.backend().clone(), codeblock::register, move || {
        code_block(spans).into_element()
    });
    runtime_shared::scheduling::drain_buffered_microtasks();

    let roots = app.with_realized(|r| r.collect_nodes());
    let mut all = Vec::new();
    for root in &roots {
        nodes(root, &mut all);
    }
    let texts: Vec<String> = all
        .iter()
        .filter_map(|n| match &n.borrow().kind {
            NodeKind::Text { content } => Some(content.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(texts, vec!["let x = 1;\nx".to_string()], "one text node carries every run");
    let scroller = all
        .iter()
        .find(|n| matches!(n.borrow().kind, NodeKind::ScrollView { .. }))
        .expect("a scroll view holds the text");
    assert!(
        matches!(scroller.borrow().kind, NodeKind::ScrollView { axis: ScrollAxis::Horizontal, .. }),
        "long lines scroll sideways rather than wrap"
    );
    std::mem::forget(app);
}
