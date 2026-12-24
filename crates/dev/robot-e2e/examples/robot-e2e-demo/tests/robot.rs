//! Host-side cross-platform E2E suite for `robot-e2e-demo`, authored in Rust.
//!
//! Each `#[idea_test]` is a real `#[test]` that drives the running app over the
//! Robot relay — the same suite runs on web, macOS, iOS, and Android:
//!
//! ```text
//! idealyst test --macos crates/dev/robot-e2e/examples/robot-e2e-demo
//! idealyst test --web   crates/dev/robot-e2e/examples/robot-e2e-demo
//! idealyst test --ios   crates/dev/robot-e2e/examples/robot-e2e-demo
//! idealyst test --web --suite smoke crates/dev/robot-e2e/examples/robot-e2e-demo   # one suite
//! idealyst test --list-suites crates/dev/robot-e2e/examples/robot-e2e-demo
//! ```
//!
//! `idealyst test` launches the app, stands up the relay, and points these
//! tests at it. A bare `cargo test` drives only a running app of this demo and
//! fails when there is none; to run them that way, start the app with the external-driver flag set so its
//! in-app demo suite stands down, then test:
//!
//! ```text
//! IDEALYST_TEST_DRIVER=1 idealyst dev --macos crates/dev/robot-e2e/examples/robot-e2e-demo   # term 1
//! cargo test -p robot-e2e-demo --test robot -- --test-threads=1         # term 2
//! ```
//!
//! Each test is the sole mutator of the state it asserts, so they're independent
//! of run order (the harness also holds the one shared app for a whole test).

use robot_test::{idea_test, json, App, ColorScheme, Orientation, Platform};

/// find → act → assert a signal: clicking the buttons drives the `count` signal
/// (exposed via `watch_signal` in the app).
#[idea_test(suites = smoke)]
fn increment_and_decrement_drive_the_count_signal(app: &mut App) {
    app.signal("count").assert_eq(0);
    app.test_id("inc").click();
    app.test_id("inc").click();
    app.signal("count").assert_eq(2);
    app.test_id("dec").click();
    app.signal("count").assert_eq(1);
}

/// An element that only mounts conditionally: hidden until its toggle is pressed.
#[idea_test]
fn secret_panel_toggles_into_existence(app: &mut App) {
    app.test_id("secret").assert_hidden();
    app.test_id("toggle-secret").click();
    app.test_id("secret").assert_visible();
}

/// Typing into the name field updates the live greeting text.
#[idea_test(suites = [smoke, input])]
fn the_greeting_follows_the_name_field(app: &mut App) {
    app.test_id("greeting").assert_text("Hello, stranger");
    app.test_id("name").type_text("Ada");
    app.test_id("greeting").assert_text("Hello, Ada");
}

/// The app's robot functions set state a test would otherwise click its way
/// to: a sync one answers at once, an async one is polled until done.
#[idea_test]
fn robot_functions_set_the_counter(app: &mut App) {
    let names: Vec<String> = app.functions().into_iter().map(|f| f.name).collect();
    assert!(names.contains(&"demo.set_count".to_string()), "{names:?}");
    assert_eq!(app.call_function("demo.set_count", json!({ "value": 5 })), json!(5));
    app.test_id("counter").assert_text("Counter: 5");
    assert_eq!(app.call_function("demo.set_count_later", json!({ "value": 9, "delay_ms": 300 })), json!(9));
    app.signal("count").assert_eq(9);
    // Leave the counter where the other tests expect it.
    app.call_function("demo.set_count", json!({ "value": 0 }));
    app.signal("count").assert_eq(0);
}

/// A tap through the platform's own input path reaches the button: real
/// events where the backend synthesizes them, UIKit's hit test on iOS.
#[idea_test]
fn a_native_tap_presses_the_button(app: &mut App) {
    app.call_function("demo.set_count", json!({ "value": 0 }));
    let how = app.test_id("inc").tap_native();
    assert!(how == "native" || how == "hit_test", "{how}");
    app.signal("count").assert_eq(1);
    app.call_function("demo.set_count", json!({ "value": 0 }));
    app.signal("count").assert_eq(0);
}

/// Under an overlay's default backdrop, a native tap doesn't reach the
/// button: a backend with a hit test refuses and says what covers it; every
/// backend leaves the count alone.
#[idea_test]
fn an_overlay_stops_a_native_tap(app: &mut App) {
    app.call_function("demo.set_count", json!({ "value": 0 }));
    // In the window, so what refuses the raw tap below is the overlay, not
    // the window's edge (an earlier test may have scrolled the screen).
    app.test_id("inc").scroll_into_view();
    app.call_function("demo.set_cover", json!({ "on": true }));
    app.test_id("cover-label").assert_visible();
    let id = app.call("find_element", json!({ "test_id": "inc" }))["id"].clone();
    match app.try_call("tap_native", json!({ "element_id": id })) {
        Err(e) => {
            assert!(e.to_string().contains("covers"), "{e}");
            eprintln!("[native tap under the overlay] refused by the hit test: {e}");
        }
        Ok(how) => eprintln!("[native tap under the overlay] injected ({how}); the overlay took it"),
    }
    std::thread::sleep(std::time::Duration::from_millis(300));
    app.signal("count").assert_eq(0);
    app.call_function("demo.set_cover", json!({ "on": false }));
    app.test_id("cover-label").assert_hidden();
}

/// An overlay with no backdrop leaves the page usable: a native tap beside
/// its content reaches the button underneath.
#[idea_test]
fn an_overlay_without_a_backdrop_leaves_the_page_tappable(app: &mut App) {
    app.call_function("demo.set_count", json!({ "value": 0 }));
    app.call_function("demo.set_cover", json!({ "on": true, "backdrop": false }));
    app.test_id("cover-label").assert_visible();
    app.test_id("inc").tap_native();
    app.signal("count").assert_eq(1);
    app.call_function("demo.set_cover", json!({ "on": false }));
    app.test_id("cover-label").assert_hidden();
    app.call_function("demo.set_count", json!({ "value": 0 }));
}

/// The last tab of a strip wider than the window: `click()` scrolls the
/// strip (and the page) until the tab is in view, then taps it.
#[idea_test]
fn click_scrolls_an_off_screen_tab_into_view(app: &mut App) {
    app.call_function("demo.set_count", json!({ "value": 0 }));
    let tab = app.call("find_element", json!({ "test_id": "tab-last" }));
    assert_eq!(tab["in_viewport"], json!(false), "the last tab starts off screen: {tab}");
    app.test_id("tab-last").click();
    app.signal("count").assert_eq(100);
    app.test_id("tab-last").assert_in_viewport();
    app.test_id("tabs").scroll_to(0.0, 0.0);
    app.call_function("demo.set_count", json!({ "value": 0 }));
    app.signal("count").assert_eq(0);
}

/// Declared for the platforms whose robot reports one: elsewhere it is
/// filtered out or ignored, never passed. `platform()` agrees with the
/// declaration wherever it runs.
#[idea_test(platforms = [web, macos])]
fn the_app_reports_the_platform_the_test_declared(app: &mut App) {
    let p = app.platform();
    assert!(p == Platform::Web || p == Platform::Macos, "{p}");
}

/// The mobile half of the declaration: run on iOS and Android, filtered
/// out (never passed) on web and the desktops.
#[idea_test(platforms = mobile, suites = smoke)]
fn a_phone_app_reports_a_mobile_platform(app: &mut App) {
    assert!(app.platform().is_mobile(), "{}", app.platform());
}

/// Keys pressed into a focused field edit it as a keyboard does — a capital
/// carries Shift, Backspace deletes — and Enter reaches the field's own
/// `on_key_down`, which submits the text.
#[idea_test(suites = input)]
fn pressed_keys_edit_a_field_and_enter_submits_it(app: &mut App) {
    app.test_id("note").fill("");
    for key in ["H", "i", "x"] {
        app.test_id("note").press_key(key);
    }
    app.signal("note").assert_eq("\"Hix\"");
    app.press_key("Backspace");
    app.signal("note").assert_eq("\"Hi\"");
    app.test_id("note").press_key("Enter");
    app.signal("submitted").assert_eq("\"Hi\"");
    // The handler took the Enter: a single-line field's text is unchanged.
    app.signal("note").assert_eq("\"Hi\"");
}

/// Tab moves keyboard focus to the next field and Shift+Tab back, through
/// the platform's own focus traversal.
#[idea_test(suites = input)]
fn tab_moves_focus_between_fields(app: &mut App) {
    app.test_id("tab-first").focus();
    app.test_id("tab-first").assert_focused(true);
    app.press_key("Tab");
    app.test_id("tab-second").assert_focused(true);
    app.test_id("tab-first").assert_focused(false);
    app.press_key("Shift+Tab");
    app.test_id("tab-first").assert_focused(true);
    app.test_id("tab-second").assert_focused(false);
}

/// `view(on_focus = …)` hears keyboard focus reaching a field inside it
/// (through each platform's own Tab traversal) and leaving it.
#[idea_test]
fn tab_into_and_out_of_a_view_reports_focus_within(app: &mut App) {
    app.test_id("focus-outer").focus();
    app.signal("focus_within").assert_eq("false");
    app.press_key("Tab");
    app.test_id("focus-inner").assert_focused(true);
    app.signal("focus_within").assert_eq("true");
    // Out again by moving focus to the field before it.
    app.test_id("focus-outer").focus();
    app.test_id("focus-outer").assert_focused(true);
    app.signal("focus_within").assert_eq("false");
}

/// Focusing a field reports it focused from the first focus after load, and
/// blurring it reports the blur. (On web, a headless browser window that
/// is not the OS's focused window delivers no `focus` event for the first
/// `element.focus()`; the state must follow the document's active element.)
#[idea_test]
fn focusing_a_field_reports_it_focused(app: &mut App) {
    // The field's own `on_focus` fires too, once per change, and its
    // `on_blur` once per blur (it lets the blur through), on every
    // platform.
    app.signal("name_focused").assert_eq(false);
    let changes: i32 = app.signal("name_focus_changes").value().parse().expect("an i32 signal");
    let blurs: i32 = app.signal("name_blurs").value().parse().expect("an i32 signal");
    app.test_id("name").focus();
    app.test_id("name").assert_focused(true);
    app.signal("name_focused").assert_eq(true);
    app.signal("name_focus_changes").assert_eq(changes + 1);
    app.signal("name_blurs").assert_eq(blurs);
    app.test_id("name").blur();
    app.test_id("name").assert_focused(false);
    app.signal("name_focused").assert_eq(false);
    app.signal("name_focus_changes").assert_eq(changes + 2);
    app.signal("name_blurs").assert_eq(blurs + 1);
}

/// Escape closes an overlay that has an `on_dismiss`, as a user's Escape
/// does on every platform.
#[idea_test]
fn escape_closes_an_overlay_with_on_dismiss(app: &mut App) {
    app.call_function("demo.set_cover", json!({ "on": true }));
    app.test_id("cover-label").assert_visible();
    app.press_key("Escape");
    app.test_id("cover-label").assert_hidden();
}

/// Escape closes a modal while a field inside it holds focus — the key goes
/// to the field first and, unconsumed, closes the topmost overlay. (The
/// typed key proves the field holds keyboard focus.)
#[idea_test]
fn escape_closes_a_modal_while_its_field_has_focus(app: &mut App) {
    app.call_function("demo.set_dialog", json!({ "open": true }));
    app.test_id("dialog-field").press_key("a");
    app.test_id("dialog-field").assert_value("a");
    app.test_id("dialog-field").assert_focused(true);
    app.press_key("Escape");
    app.test_id("dialog-field").assert_hidden();
}

/// REGRESSION (Android tablet, robot-e2e demo): closing a modal whose
/// field had focus put focus on a field of the page the user never
/// touched. Android re-requests focus from the window's root when the
/// focused view goes away, and that walk, in touch mode, stops at the first
/// visible text field — here the name field, on screen once the page has
/// scrolled down. Focus now rests on the backend's host root, as it rests
/// nowhere on iOS and web. Below the fold first, as the suite that found it
/// had scrolled; the check runs on every platform, which must all agree.
#[idea_test]
fn regression_closing_a_modal_with_its_field_focused_focuses_nothing_else(app: &mut App) {
    app.test_id("page-end").click();
    app.call_function("demo.set_dialog", json!({ "open": true }));
    app.test_id("dialog-field").press_key("a");
    app.test_id("dialog-field").assert_focused(true);
    app.press_key("Escape");
    app.test_id("dialog-field").assert_hidden();
    app.signal("name_focused").assert_eq(false);
    for field in ["name", "email", "focus-outer", "focus-inner"] {
        app.test_id(field).assert_focused(false);
    }
}

/// Regression: on web the overlay's window Escape listener closed the
/// dialog even when the focused field's `on_key_down` prevented Escape —
/// iOS, Android and macOS keep it open. A prevented Escape is the field's.
#[idea_test]
fn a_field_that_claims_escape_keeps_its_dialog_open(app: &mut App) {
    app.call_function("demo.set_dialog", json!({ "open": true }));
    for key in ["k", "e", "e", "p"] {
        app.test_id("dialog-field").press_key(key);
    }
    app.test_id("dialog-field").assert_value("keep");
    app.test_id("dialog-field").press_key("Escape");
    app.test_id("dialog-field").assert_visible();
    app.call_function("demo.set_dialog", json!({ "open": false }));
    app.test_id("dialog-field").assert_hidden();
}

/// A deep link through navigators that each mount only after their
/// screen's data loads opens the whole path in one call — and the query it
/// carries is on the navigator state.
#[idea_test]
fn open_link_reaches_navigators_that_mount_late(app: &mut App) {
    assert!(app.open_link("robote2e://projects/7/schedule?asset_tag=~7781"));
    app.test_id("nav-schedule").assert_visible();
    app.assert_query("asset_tag", "~7781");
    let navs = app.navigators();
    let leaf = navs
        .iter()
        .find(|n| n.active_path.as_deref() == Some("/projects/7/schedule"))
        .unwrap_or_else(|| panic!("no navigator shows the link: {navs:?}"));
    assert_eq!(leaf.href.as_deref(), Some("/projects/7/schedule?asset_tag=~7781"));
    // Back to the start for the rest of the suite.
    assert!(app.open_link("robote2e://"));
    app.test_id("nav-home").assert_visible();
}

/// The value of an `i32` signal the app watches.
fn read_i32(app: &mut App, name: &str) -> i32 {
    app.signal(name).value().parse().unwrap_or_else(|e| panic!("{name} is not an i32: {e}"))
}

/// `context_click` opens a row's context menu the way the platform's user
/// does: a right click with a mouse, a long press on a phone.
#[idea_test]
fn context_click_opens_a_rows_menu(app: &mut App) {
    let (right, held) = (read_i32(app, "menu_right_clicks"), read_i32(app, "menu_long_presses"));
    app.test_id("menu-row").context_click();
    if app.platform().is_mobile() {
        app.signal("menu_long_presses").assert_eq(held + 1);
        app.test_id("menu-state").assert_text("Row menu: long press");
    } else {
        app.signal("menu_right_clicks").assert_eq(right + 1);
        app.test_id("menu-state").assert_text("Row menu: right click");
    }
}

/// A long press held past the recognizer's threshold opens the menu on
/// every platform, a mouse's held button included.
#[idea_test]
fn a_long_press_opens_a_rows_menu(app: &mut App) {
    let held = read_i32(app, "menu_long_presses");
    app.test_id("menu-row").long_press(robot_test::LONG_PRESS);
    app.signal("menu_long_presses").assert_eq(held + 1);
    app.test_id("menu-state").assert_text("Row menu: long press");
}

/// `load_url` boots the app at an address: the navigators open the URL's
/// path from the first frame, and the app's state starts over.
#[idea_test(platforms = [web, android])]
fn load_url_boots_the_app_at_a_path(app: &mut App) {
    app.load_url("/projects/7/schedule");
    app.test_id("nav-schedule").assert_visible();
    let navs = app.navigators();
    assert!(
        navs.iter().any(|n| n.active_path.as_deref() == Some("/projects/7/schedule")),
        "no navigator shows the loaded path: {navs:?}"
    );
    app.signal("count").assert_eq(0);
    // Back to the start for the rest of the suite.
    app.load_url("/");
    app.test_id("nav-home").assert_visible();
}

/// A cookie set before a page load is there when the app boots: the
/// browser lists it (HttpOnly too) and the page's scripts read the one
/// they may. Cleared afterwards so other tests boot without it.
#[idea_test(platforms = [web])]
fn cookies_set_before_a_load_reach_the_booted_page(app: &mut App) {
    use robot_test::Cookie;
    app.clear_cookies();
    app.set_cookie(Cookie::new("theme", "dark"));
    app.set_cookie(Cookie::new("device", "k1").http_only());
    app.load_url("/");
    let mut names: Vec<String> = app.cookies().into_iter().map(|c| c.name).collect();
    names.sort();
    assert_eq!(names, ["device", "theme"]);
    let visible = app.call_function("demo.page_cookies", json!({}));
    assert_eq!(visible, json!("theme=dark"), "HttpOnly `device` is hidden from scripts");
    app.clear_cookie("device");
    assert_eq!(app.cookies().len(), 1);
    app.clear_cookies();
    assert!(app.cookies().is_empty());
}

/// Regression (CrewForge 2026-11-03): a button below the fold of a page no
/// `scroll_view` holds (`demo.set_tall_page`: a block taller than the
/// window under the screen's scroll view). On the web the document itself
/// scrolls; `click()` never scrolled it and failed with "outside the
/// window". Web only: a native window doesn't scroll, so there the button
/// is out of reach.
#[idea_test(platforms = [web])]
fn regression_click_reaches_a_button_below_the_fold_of_a_page(app: &mut App) {
    app.call_function("demo.set_tall_page", json!({ "on": true }));
    let before = read_i32(app, "page_bottom_taps");
    let bottom = app.call("find_element", json!({ "test_id": "page-bottom" }));
    assert_eq!(bottom["in_viewport"], json!(false), "below the fold: {bottom}");
    app.test_id("page-bottom").click();
    app.test_id("page-bottom").assert_in_viewport();
    app.signal("page_bottom_taps").assert_eq(before + 1);
    let scrolled = app.call_function("demo.page_scroll_y", json!({}));
    assert!(scrolled.as_f64().is_some_and(|y| y > 0.0), "the document scrolled: {scrolled}");
    app.call_function("demo.set_tall_page", json!({ "on": false }));
    app.test_id("page-bottom").assert_hidden();
}

/// The screen is a vertical `scroll_view` taller than a phone's window:
/// `click()` scrolls it until the button at its end is in view, then taps
/// it — on every platform.
#[idea_test]
fn click_scrolls_the_screen_to_a_button_below_the_fold(app: &mut App) {
    let before = read_i32(app, "page_end_taps");
    app.test_id("page-end").click();
    app.test_id("page-end").assert_in_viewport();
    app.signal("page_end_taps").assert_eq(before + 1);
}

/// A to-do struck through once it is marked done: the resolved style, read
/// back (`get_style`) — the browser's computed style on web, the rules the
/// backend was handed on native.
#[idea_test]
fn a_done_todo_is_struck_through(app: &mut App) {
    let style = app.test_id("todo-item").style();
    assert!(!style.is_line_through(), "not done yet: {style:?}");
    app.test_id("todo-toggle").click();
    app.signal("todo_done").assert_eq(true);
    app.test_id("todo-item").assert_style(|s| s.is_line_through());
    app.test_id("todo-toggle").click();
    app.test_id("todo-item").assert_style(|s| !s.is_line_through());
}

/// An email field reports the email keyboard — the kind it asked for and,
/// where the platform has a soft keyboard, the one the native widget holds.
#[idea_test]
fn an_email_field_reports_the_email_keyboard(app: &mut App) {
    app.test_id("email").assert_keyboard("email");
    assert_eq!(app.test_id("email").keyboard().as_deref(), Some("email"));
    app.test_id("name").assert_keyboard("default");
}

fn frame(app: &mut App, id: &str) -> (f64, f64, f64, f64) {
    let el = app.call("find_element", json!({ "test_id": id }));
    let f = app.call("get_absolute_frame", json!({ "element_id": el["id"] }));
    let n = |k: &str| f[k].as_f64().unwrap_or_else(|| panic!("{id}: no {k} in {f}"));
    (n("x"), n("y"), n("width"), n("height"))
}

/// want_42e78771: a rail its base style collapses and its `md` overlay
/// opens reads visible once a resize crosses `md`, and hidden again below.
#[idea_test(platforms = [web, macos])]
fn a_resize_across_md_shows_what_the_overlay_opens(app: &mut App) {
    app.set_viewport(390.0, 844.0);
    let rail = app.call("find_element", json!({ "test_id": "rail" }));
    assert_eq!(rail["visible"], json!(false), "collapsed below md: {rail}");
    app.set_viewport(1100.0, 900.0);
    let rail = app.call("find_element", json!({ "test_id": "rail" }));
    assert_eq!(rail["visible"], json!(true), "opened by the md overlay after the resize: {rail}");
    app.set_viewport(390.0, 844.0);
    let rail = app.call("find_element", json!({ "test_id": "rail" }));
    assert_eq!(rail["visible"], json!(false), "collapsed again: {rail}");
}

/// want_2497c37b: a panel stacked under a record taller than the window is
/// measured where it is drawn, below the fold, before anything scrolls,
/// including after a resize brings the stacked layout back.
#[idea_test(platforms = [web, macos])]
fn a_frame_below_the_fold_is_where_it_is_drawn(app: &mut App) {
    for (w, h) in [(390.0, 844.0), (1100.0, 900.0), (390.0, 844.0)] {
        app.set_viewport(w, h);
        let (rx, ry, rw, rh) = frame(app, "record");
        let (px, py, _, _) = frame(app, "panel");
        if w < 768.0 {
            assert!(py >= ry + rh - 1.0, "at {w}: the panel (y {py}) is under the record ({ry}..{})", ry + rh);
        } else {
            assert!(px >= rx + rw - 1.0, "at {w}: the panel (x {px}) is beside the record (ends {})", rx + rw);
        }
    }
}

/// Turning the device is its own reflow: the split layout stacks the
/// panel under the record (rail collapsed) below `md` and sets them side by
/// side (rail open) from `md`. A phone crosses `md` when it turns; a tablet
/// is `md` upright and wider turned. After every turn the layout must match
/// the breakpoint the app reports. The harness turns the screen back after
/// the test.
#[idea_test(platforms = [web, ios, android], form = [phone, tablet])]
fn turning_the_device_reflows_the_split_layout(app: &mut App) {
    let check = |app: &mut App, when: &str| {
        let v = app.viewport();
        let wide = v.breakpoint != "xs" && v.breakpoint != "sm";
        let (rx, ry, rw, rh) = frame(app, "record");
        let (px, py, _, _) = frame(app, "panel");
        let rail = app.call("find_element", json!({ "test_id": "rail" }));
        let layout = (py >= ry + rh - 1.0, px >= rx + rw - 1.0, rail["visible"] == json!(true));
        assert_eq!(layout, (!wide, wide, wide), "{when}: stacked below md, side by side from it; {v:?}");
        v
    };
    let upright = check(app, "upright");
    assert_eq!(upright.orientation(), Orientation::Portrait, "a phone or tablet row starts upright");
    app.set_orientation(Orientation::Landscape);
    let turned = check(app, "turned");
    assert!(turned.width > turned.height && turned.width > upright.width, "turned: {turned:?}");
    app.set_orientation(Orientation::Portrait);
    let back = check(app, "upright again");
    assert_eq!((back.width, back.height), (upright.width, upright.height));
}

/// The Robot holds what the app sees of its situation, the same on every
/// platform: dark mode reaches `system_color_scheme()` and a style that
/// follows it, and focus, visibility and reduce-motion reach their
/// signals. The harness releases them after the test; the next test's
/// start checks that release on its own.
#[idea_test]
fn the_robot_holds_the_apps_appearance_and_situation(app: &mut App) {
    app.set_color_scheme(ColorScheme::Dark);
    app.set_reduce_motion(true);
    app.set_app_focused(false);
    app.set_app_visible(false);
    app.test_id("situation").assert_text("dark · unfocused · hidden · reduced motion");
    let swatch = app.test_id("swatch").style();
    assert_eq!(swatch.background, Some([0.0, 0.0, 0.0, 1.0]), "the swatch follows dark mode: {swatch:?}");
    let state = app.app_state();
    assert_eq!(
        (state.color_scheme, state.focused, state.visible, state.reduce_motion),
        (ColorScheme::Dark, false, false, true)
    );

    app.set_color_scheme(ColorScheme::Light);
    app.set_app_focused(true);
    app.set_app_visible(true);
    app.test_id("situation").assert_text("light · focused · visible · reduced motion");
    let swatch = app.test_id("swatch").style();
    assert_eq!(swatch.background, Some([1.0, 1.0, 1.0, 1.0]), "the swatch follows light mode: {swatch:?}");
}

/// A device-class test: it runs where the app is phone-sized (its
/// breakpoint, from the app's own table) and is reported not applicable
/// elsewhere, so `idealyst test` across the matrix shows it once per class.
#[idea_test(form = phone)]
fn a_phone_test_runs_only_on_a_phone(app: &mut App) {
    let class = app.device_class();
    assert_eq!(class.form, Some(robot_test::Form::Phone), "{class:?}");
}

/// Regression (LumiTask #3665): on a phone, a row in one of a page's module
/// cards (each a framed table in its own horizontal scroller, inside the
/// page's vertical scroll view) is scrolled wholly into the window. The
/// rows sit a fraction of a pixel off the grid; `scroll_into_view` asked
/// for the exact offset that brought a row's end to the window's, the
/// browser kept whole CSS pixels and left the row 0.3 px past the bottom
/// edge, and every retry asked for the same offset and moved nothing.
#[idea_test(form = phone)]
fn module_card_rows_scroll_wholly_into_view_on_a_phone(app: &mut App) {
    app.call_function("demo.set_module_cards", json!({ "on": true }));
    let height = app.viewport().height;
    // Down the page card by card, then back up to the first, so the
    // reveal aligns rows to both edges of the window.
    for card in [1, 3, 5, 7, 0] {
        let row = format!("Card {card} row 3");
        app.label(&row).scroll_into_view();
        let id = app.call("find_element", json!({ "label": row }))["id"].as_u64().expect("the row is registered");
        let f = app.call("get_absolute_frame", json!({ "element_id": id }));
        let (y, h) = (f["y"].as_f64().unwrap(), f["height"].as_f64().unwrap());
        assert!(y >= 0.0 && y + h <= height, "{row} sits at y {y}..{} in a {height} px window", y + h);
        // Shown whole, a second reveal moves nothing.
        app.label(&row).scroll_into_view();
        let again = app.call("get_absolute_frame", json!({ "element_id": id }));
        assert_eq!(again["y"], f["y"], "{row} moved on a second scroll_into_view");
    }
    app.call_function("demo.set_module_cards", json!({ "on": false }));
}
