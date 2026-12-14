//! The projects backend, as a stand-in: every call answers after a short
//! delay, the way a real request would. Declare it with `mod api;` and
//! call it; don't edit it.
//!
//! - Two projects: "Website" (id 1) and "Mobile app" (id 2).
//! - Marking the task "Flaky export" done or not done always fails.

use std::cell::{Cell, RefCell};
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll, Waker};

/// How long each call takes, in milliseconds.
pub const LATENCY_MS: i32 = 800;

#[derive(Clone, Debug, PartialEq)]
pub struct Task {
    pub id: u32,
    pub title: String,
    pub done: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Project {
    pub id: u32,
    pub name: String,
    pub tasks: Vec<Task>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ApiError {
    pub message: String,
}

thread_local! {
    static NEXT_TASK: Cell<u32> = const { Cell::new(100) };
}

fn task(id: u32, title: &str, done: bool) -> Task {
    Task { id, title: title.to_string(), done }
}

/// Every project with its tasks, after [`LATENCY_MS`].
pub async fn list_projects() -> Result<Vec<Project>, ApiError> {
    after(LATENCY_MS).await;
    Ok(vec![
        Project {
            id: 1,
            name: "Website".to_string(),
            tasks: vec![task(1, "Write the launch post", false), task(2, "Flaky export", false), task(3, "Fix the footer", true), task(4, "Compress images", false)],
        },
        Project { id: 2, name: "Mobile app".to_string(), tasks: vec![task(5, "Sign-in screen", false), task(6, "Push alerts", false)] },
    ])
}

/// Mark task `task_id` (titled `title`) done or not done, after
/// [`LATENCY_MS`]. Always fails for "Flaky export".
pub async fn set_done(task_id: u32, title: String, done: bool) -> Result<(), ApiError> {
    let _ = (task_id, done);
    after(LATENCY_MS).await;
    if title == "Flaky export" {
        Err(ApiError { message: "The task service rejected the change.".to_string() })
    } else {
        Ok(())
    }
}

/// Add a task titled `title` to project `project_id`, after [`LATENCY_MS`].
pub async fn add_task(project_id: u32, title: String) -> Result<Task, ApiError> {
    let _ = project_id;
    after(LATENCY_MS).await;
    let id = NEXT_TASK.with(|n| {
        n.set(n.get() + 1);
        n.get()
    });
    Ok(Task { id, title, done: false })
}

/// A future that is ready `ms` milliseconds after it is first polled.
fn after(ms: i32) -> impl Future<Output = ()> {
    struct After {
        ms: i32,
        state: Option<Rc<RefCell<(bool, Option<Waker>)>>>,
    }
    impl Future for After {
        type Output = ();
        fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
            let ms = self.ms;
            let state = self.state.get_or_insert_with(|| {
                let state = Rc::new(RefCell::new((false, None::<Waker>)));
                let fire = state.clone();
                idealyst::after_ms_detached(ms, move || {
                    let waker = {
                        let mut s = fire.borrow_mut();
                        s.0 = true;
                        s.1.take()
                    };
                    if let Some(w) = waker {
                        w.wake();
                    }
                });
                state
            });
            let mut s = state.borrow_mut();
            if s.0 {
                Poll::Ready(())
            } else {
                s.1 = Some(cx.waker().clone());
                Poll::Pending
            }
        }
    }
    After { ms, state: None }
}
