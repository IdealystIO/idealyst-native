//! Linux: the badge and progress reach the session bus as
//! `com.canonical.Unity.LauncherEntry.Update` signals, read back by a
//! subscriber on the same bus. Needs a session bus: run it under
//! `dbus-run-session` (Docker on the Mac). Without one it says so and passes.

#[cfg(target_os = "linux")]
fn main() {
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::time::{Duration, Instant};

    use app_icon::{is_supported, set_badge, set_progress, Badge, Capability};
    use gtk4::prelude::*;
    use gtk4::{gio, glib};

    let Ok(bus) = gio::bus_get_sync(gio::BusType::Session, None::<&gio::Cancellable>) else {
        println!("linux_launcher: SKIP (no session bus)");
        return;
    };
    assert!(!is_supported(Capability::Badge), "no GApplication id yet");
    let app = gio::Application::new(Some("io.idealyst.AppIconTest"), gio::ApplicationFlags::NON_UNIQUE);
    app.set_default();
    assert!(is_supported(Capability::Badge) && is_supported(Capability::Progress));
    assert!(!is_supported(Capability::BadgeDot) && !is_supported(Capability::Icon));

    let seen: Rc<RefCell<Vec<(String, glib::VariantDict)>>> = Rc::default();
    let sink = seen.clone();
    let _sub = bus.signal_subscribe(
        None,
        Some("com.canonical.Unity.LauncherEntry"),
        Some("Update"),
        None,
        None,
        gio::DBusSignalFlags::NONE,
        move |_, _, _, _, _, params| {
            let uri: String = params.child_value(0).get().expect("the app URI");
            let props = glib::VariantDict::new(Some(&params.child_value(1)));
            sink.borrow_mut().push((uri, props));
        },
    );
    let wait_for = |n: usize| {
        let ctx = glib::MainContext::default();
        let until = Instant::now() + Duration::from_secs(5);
        while seen.borrow().len() < n && Instant::now() < until {
            ctx.iteration(false);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(seen.borrow().len() >= n, "{} of {n} updates arrived", seen.borrow().len());
    };
    let get = |i: usize, key: &str| seen.borrow()[i].1.lookup_value(key, None).expect(key);

    set_badge(Some(Badge::Count(5)));
    wait_for(1);
    assert_eq!(seen.borrow()[0].0, "application://io.idealyst.AppIconTest.desktop");
    assert_eq!(get(0, "count").get::<i64>(), Some(5));
    assert_eq!(get(0, "count-visible").get::<bool>(), Some(true));

    set_progress(Some(0.25));
    wait_for(2);
    assert_eq!(get(1, "progress").get::<f64>(), Some(0.25));
    assert_eq!(get(1, "progress-visible").get::<bool>(), Some(true));

    set_badge(None);
    set_progress(None);
    wait_for(4);
    assert_eq!(get(2, "count-visible").get::<bool>(), Some(false));
    assert_eq!(get(3, "progress-visible").get::<bool>(), Some(false));
    println!("linux_launcher: ok");
}

#[cfg(not(target_os = "linux"))]
fn main() {}
