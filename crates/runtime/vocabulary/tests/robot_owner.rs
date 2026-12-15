//! The executor is process-wide. Poll after the handler and world have exited.
#![cfg(feature = "robot")]

use host_mock::Harness;
use runtime_scene::{component_scope, realize};
use runtime_shared::{
    __serde_json::json,
    driver::{self, AsyncExecutor},
};
use runtime_vocabulary::{
    builders::pressable,
    robot::{bridge::invoke_command, Query, Robot},
};
use std::{
    cell::RefCell,
    future::Future,
    pin::Pin,
    task::{Context, Poll, Waker},
};

type Task = Pin<Box<dyn Future<Output = ()>>>;
thread_local! { static TASK: RefCell<Option<Task>> = const { RefCell::new(None) }; }
struct Queue;
impl AsyncExecutor for Queue {
    fn spawn(&self, future: Task) {
        TASK.with(|slot| slot.replace(Some(future)));
    }
}

#[test]
fn a_request_polled_outside_the_world_keeps_its_spawning_component() {
    driver::install_async_executor(Box::new(Queue));
    test_net::track_in_flight();
    let h = Harness::new();
    let robot = Robot::new();
    robot.reset();
    let _tree = h.world.enter(|| {
        let button = component_scope(|| {
            pressable(|| {
                driver::spawn_detached(async {
                    assert!(!runtime_world::is_entered());
                    let _request = test_net::begin("GET", "/orders");
                    std::future::pending::<()>().await;
                });
            })
            .test_id("orders")
            .build()
        });
        realize(&h.backend, &h.registry, button)
    });
    let button = robot.find(Query::test_id("orders")).unwrap();
    robot.click(&button).unwrap();
    let mut task = TASK.with(|slot| slot.take().unwrap());
    let wait = || invoke_command("wait_settled", &json!({"selector":{"test_id":"orders"}}));
    assert!(wait().is_ok());
    assert_eq!(
        task.as_mut().poll(&mut Context::from_waker(Waker::noop())),
        Poll::Pending
    );
    assert!(runtime_world::robot_owner::current().is_none());
    assert!(wait().is_err());
    drop(task);
    assert!(wait().is_ok());
}
