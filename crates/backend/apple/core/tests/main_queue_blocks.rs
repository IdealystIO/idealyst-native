//! Entry point for the main-queue block release test. Body in
//! `apple/main_queue_blocks_body.rs` for the same reason as
//! `shadow_layer_calayer`: it only compiles on an Apple host.

#[cfg(any(target_os = "ios", target_os = "tvos", target_os = "macos"))]
#[path = "apple/main_queue_blocks_body.rs"]
mod body;

fn main() {
    #[cfg(any(target_os = "ios", target_os = "tvos", target_os = "macos"))]
    body::run();
    #[cfg(not(any(target_os = "ios", target_os = "tvos", target_os = "macos")))]
    println!("main_queue_blocks: Apple targets only — skipped");
}
