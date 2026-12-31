//! A thread that never returns to Java (the image workers, a waker firing
//! on one) gets no JNI frame pop, so nothing frees the local references it
//! makes: each fetch pinned its URL, connection, stream, encoded `byte[]`
//! and decoded `Bitmap` for the life of the process, and each wake its
//! runnable. These paths open a local frame of their own. No JVM runs on
//! the host, and a device check needs a live app with remote images and a
//! heap or local-reference-table probe, so these pin the frames in the
//! source.

const IMAGE: &str = include_str!("imp/primitives/image.rs");
const EXECUTOR: &str = include_str!("imp/async_executor.rs");

/// The body of the first fn whose signature starts with `signature`, up to
/// the next top-level-in-module closing brace at its indentation.
fn body<'a>(src: &'a str, signature: &str) -> &'a str {
    let from = src.find(signature).unwrap_or_else(|| panic!("{signature} is gone"));
    let line_start = src[..from].rfind('\n').map_or(0, |i| i + 1);
    let indent = &src[line_start..from];
    let end_marker = format!("\n{indent}}}\n");
    let len = src[from..].find(&end_marker).unwrap_or_else(|| panic!("{signature} has no end"));
    &src[from..from + len]
}

#[test]
fn regression_image_worker_fetch_frees_its_jni_locals() {
    let fetch = body(IMAGE, "fn fetch_and_decode(");
    assert!(fetch.contains("with_local_frame("), "the fetch runs without a local frame: {fetch}");
}

#[test]
fn regression_a_wake_off_main_frees_its_jni_locals() {
    let dispatch = body(EXECUTOR, "fn dispatch_poll(");
    assert!(dispatch.contains("with_local_frame("), "the wake posts without a local frame: {dispatch}");
}

/// Finding an app class off main is a `ClassLoader.loadClass` call through
/// Java; a wake reuses the class and constructor looked up once.
#[test]
fn a_wake_reuses_the_cached_poll_class() {
    let post = body(EXECUTOR, "pub(crate) fn construct_and_post_async_poll(");
    assert!(!post.contains("find_app_class"), "a wake looks the class up again: {post}");
}

/// A wake claims its task's slot and only the poll releases it, so a post
/// the looper refuses has to release it too, or the task never wakes again.
#[test]
fn a_refused_post_frees_the_wake_slot() {
    let dispatch = body(EXECUTOR, "fn dispatch_poll(");
    assert!(dispatch.contains("Ok(true)"), "a refused post is taken as posted: {dispatch}");
    assert!(dispatch.contains("QUEUED.release(id)"), "a refused post keeps the slot: {dispatch}");
}
