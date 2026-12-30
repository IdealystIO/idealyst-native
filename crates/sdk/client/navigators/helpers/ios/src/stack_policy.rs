//! The decisions the stack presenter makes about the container, apart from
//! UIKit, so they run off-device: `tests/stack_policy.rs` compiles this file
//! on the host.

/// How many levels the user popped, given what the container shows, what the
/// presenter believes it holds, and whether the two matched when last looked
/// at. A container that isn't in step is one UIKit has not been given (or
/// has not made) a move of ours, so it reports nothing.
pub(crate) fn user_pops(actual: usize, believed: usize, in_step: bool) -> usize {
    if in_step {
        believed.saturating_sub(actual)
    } else {
        0
    }
}

/// The containers' stack for exactly `screens`, bottom first: the holder
/// that already `holds` a screen is kept, any other screen gets a new one
/// from `make`. Also returns the positions in `held` that were left out,
/// whose screens have to be freed.
pub(crate) fn restack<S, H: Clone>(
    held: &[H],
    screens: &[S],
    holds: impl Fn(&H, &S) -> bool,
    mut make: impl FnMut(&S) -> H,
) -> (Vec<H>, Vec<usize>) {
    let mut kept = vec![false; held.len()];
    let next = screens
        .iter()
        .map(|screen| match held.iter().position(|h| holds(h, screen)) {
            Some(at) => {
                kept[at] = true;
                held[at].clone()
            }
            None => make(screen),
        })
        .collect();
    let dropped = (0..held.len()).filter(|at| !kept[*at]).collect();
    (next, dropped)
}
