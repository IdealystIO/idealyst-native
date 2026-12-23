//! Picking one file out of an image's `srcset` for a backend that shows a
//! single `src` (every native backend; a browser picks for itself).
//!
//! One pure function, [`pick_source`], used by `mount_image` whenever the
//! backend says it doesn't pick (`ImageOps::picks_image_candidates`). It
//! follows the HTML selection model so an app looks the same on the web
//! and natively:
//!
//! - A width candidate (`800w`) has the density `w / slot width`, where the
//!   slot width is how wide the image is shown ([`slot_width`], from the
//!   `sizes` list and the viewport). A density candidate (`2x`) has its own.
//! - The `src` joins as a `1x` candidate when the set has no width
//!   candidates and no `1x` one (as in HTML).
//! - The pick is the lowest density that still covers the display scale;
//!   when none does, the highest. Equal densities keep the author's order.
//!
//! `mount_image` re-runs it when the `src`, the set, the viewport width or
//! the display scale changes.

use runtime_shared::primitives::image::{CandidateDescriptor, ImageSrcSet};

/// The CSS pixels one `em` stands for in a `sizes` length: the browser
/// default font size, which `sizes` resolves against (not the page's).
const SIZES_EM_PX: f32 = 16.0;

/// How wide the image is shown, in logical pixels: the first entry of
/// `sizes` whose condition holds for a viewport `viewport_width` wide, or
/// the viewport width when there is no `sizes`, no entry matches, or an
/// entry can't be read. Supports what `sizes` lists are written with:
/// `(min-width: …)` and `(max-width: …)` conditions (joined with `and`) and
/// lengths in `px`, `vw`, `em` and `rem`. An entry using anything else
/// (`calc()`, `orientation`) is skipped, as a browser skips an invalid one.
pub(crate) fn slot_width(sizes: Option<&str>, viewport_width: f32) -> f32 {
    let Some(sizes) = sizes else { return viewport_width };
    for entry in sizes.split(',') {
        let entry = entry.trim();
        if entry.is_empty() {
            continue;
        }
        let (condition, length) = match entry.rfind(')') {
            Some(close) if entry.starts_with('(') => (Some(&entry[..=close]), entry[close + 1..].trim()),
            _ => (None, entry),
        };
        let Some(width) = length_px(length, viewport_width) else { continue };
        match condition {
            None => return width,
            Some(c) if condition_holds(c, viewport_width) == Some(true) => return width,
            Some(_) => {}
        }
    }
    viewport_width
}

/// A `sizes` length in logical pixels, or `None` when it isn't one of the
/// supported forms.
fn length_px(s: &str, viewport_width: f32) -> Option<f32> {
    let s = s.trim();
    let (number, factor) = if let Some(n) = s.strip_suffix("px") {
        (n, 1.0)
    } else if let Some(n) = s.strip_suffix("vw") {
        (n, viewport_width / 100.0)
    } else if let Some(n) = s.strip_suffix("rem").or_else(|| s.strip_suffix("em")) {
        (n, SIZES_EM_PX)
    } else {
        return None;
    };
    let v: f32 = number.trim().parse().ok()?;
    (v.is_finite() && v >= 0.0).then_some(v * factor)
}

/// Whether a `sizes` media condition holds: `(min-width: 600px)`,
/// `(max-width: 40em)`, or several joined with `and`. `None` for one it
/// can't read.
fn condition_holds(condition: &str, viewport_width: f32) -> Option<bool> {
    let mut all = true;
    for part in condition.split(" and ") {
        let inner = part.trim().strip_prefix('(')?.strip_suffix(')')?;
        let (feature, value) = inner.split_once(':')?;
        let value = length_px(value, viewport_width)?;
        let holds = match feature.trim() {
            "min-width" => viewport_width >= value,
            "max-width" => viewport_width <= value,
            _ => return None,
        };
        all &= holds;
    }
    Some(all)
}

/// The URL to show from `set` (falling back to `src`) for an image shown
/// `slot_width` logical pixels wide on a display of `scale` device pixels
/// per logical pixel. See the module docs for the rule.
///
/// A slot width of 0 or less (the viewport not reported yet, as on an
/// Android cold boot) can't give a width candidate a density, so the
/// largest file is shown until a real width arrives and the pick re-runs.
pub(crate) fn pick_source<'a>(src: &'a str, set: &'a ImageSrcSet, slot_width: f32, scale: f32) -> &'a str {
    let has_width = set.candidates.iter().any(|c| matches!(c.descriptor, CandidateDescriptor::Width(_)));
    if has_width && slot_width <= 0.0 {
        let largest = set
            .candidates
            .iter()
            .filter_map(|c| match c.descriptor {
                CandidateDescriptor::Width(w) => Some((w, c.url.as_str())),
                CandidateDescriptor::Density(_) => None,
            })
            .fold(None::<(u32, &str)>, |best, (w, url)| match best {
                Some((bw, _)) if bw >= w => best,
                _ => Some((w, url)),
            });
        return largest.map(|(_, url)| url).unwrap_or(src);
    }
    let mut options: Vec<(f32, &str)> = set
        .candidates
        .iter()
        .map(|c| {
            let density = match c.descriptor {
                CandidateDescriptor::Density(x) => x,
                CandidateDescriptor::Width(w) => w as f32 / slot_width,
            };
            (density, c.url.as_str())
        })
        .filter(|(d, _)| d.is_finite() && *d > 0.0)
        .collect();
    if !src.is_empty() && !has_width && !options.iter().any(|(d, _)| *d == 1.0) {
        options.push((1.0, src));
    }
    if options.is_empty() {
        return src;
    }
    // Stable, so equal densities keep the author's order.
    options.sort_by(|a, b| a.0.total_cmp(&b.0));
    options
        .iter()
        .find(|(d, _)| *d >= scale)
        .or(options.last())
        .map(|(_, url)| *url)
        .unwrap_or(src)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn widths() -> ImageSrcSet {
        ImageSrcSet::new().width("s.jpg", 400).width("m.jpg", 800).width("l.jpg", 1600)
    }

    #[test]
    fn a_width_candidate_is_picked_by_slot_width_times_scale() {
        let set = widths();
        // 400 logical px at 1x wants 400 device px.
        assert_eq!(pick_source("src.jpg", &set, 400.0, 1.0), "s.jpg");
        // At 2x it wants 800.
        assert_eq!(pick_source("src.jpg", &set, 400.0, 2.0), "m.jpg");
        // At 3x it wants 1200: the smallest that covers it is 1600.
        assert_eq!(pick_source("src.jpg", &set, 400.0, 3.0), "l.jpg");
        // Wider than the largest: the largest.
        assert_eq!(pick_source("src.jpg", &set, 1000.0, 2.0), "l.jpg");
        // A small slot on a 1x screen: the smallest that covers it.
        assert_eq!(pick_source("src.jpg", &set, 100.0, 1.0), "s.jpg");
    }

    #[test]
    fn exactly_covering_counts_as_covering() {
        assert_eq!(pick_source("", &widths(), 800.0, 1.0), "m.jpg");
        assert_eq!(pick_source("", &widths(), 801.0, 1.0), "l.jpg");
    }

    #[test]
    fn author_order_does_not_matter() {
        let set = ImageSrcSet::new().width("l.jpg", 1600).width("s.jpg", 400).width("m.jpg", 800);
        assert_eq!(pick_source("", &set, 400.0, 2.0), "m.jpg");
    }

    #[test]
    fn density_candidates_and_src_as_1x() {
        let set = ImageSrcSet::new().density("a@2x.png", 2.0).density("a@3x.png", 3.0);
        assert_eq!(pick_source("a.png", &set, 0.0, 1.0), "a.png", "src joins as 1x");
        assert_eq!(pick_source("a.png", &set, 0.0, 2.0), "a@2x.png");
        assert_eq!(pick_source("a.png", &set, 0.0, 2.5), "a@3x.png");
        assert_eq!(pick_source("a.png", &set, 0.0, 4.0), "a@3x.png", "nothing covers 4x: the highest");
    }

    #[test]
    fn src_does_not_join_when_a_1x_candidate_or_width_candidates_exist() {
        let set = ImageSrcSet::new().density("one.png", 1.0).density("two.png", 2.0);
        assert_eq!(pick_source("src.png", &set, 0.0, 1.0), "one.png");
        // With width candidates the src never joins: a 1x screen and a
        // 400px slot pick the 400w file, not the src.
        assert_eq!(pick_source("src.jpg", &widths(), 400.0, 1.0), "s.jpg");
    }

    #[test]
    fn an_empty_set_shows_the_src() {
        assert_eq!(pick_source("src.jpg", &ImageSrcSet::new(), 400.0, 2.0), "src.jpg");
    }

    #[test]
    fn an_unknown_slot_width_shows_the_largest_width_candidate() {
        assert_eq!(pick_source("src.jpg", &widths(), 0.0, 2.0), "l.jpg");
    }

    #[test]
    fn equal_densities_keep_the_author_order() {
        let set = ImageSrcSet::new().density("first.png", 2.0).density("second.png", 2.0);
        assert_eq!(pick_source("", &set, 0.0, 2.0), "first.png");
    }

    #[test]
    fn nonsense_densities_are_dropped() {
        let set = ImageSrcSet::new().density("zero.png", 0.0).density("nan.png", f32::NAN).density("ok.png", 2.0);
        assert_eq!(pick_source("", &set, 0.0, 1.0), "ok.png");
    }

    #[test]
    fn slot_width_defaults_to_the_viewport() {
        assert_eq!(slot_width(None, 390.0), 390.0);
        assert_eq!(slot_width(Some(""), 390.0), 390.0);
    }

    #[test]
    fn slot_width_takes_the_first_matching_entry() {
        let sizes = "(max-width: 600px) 100vw, (max-width: 1200px) 50vw, 400px";
        assert_eq!(slot_width(Some(sizes), 390.0), 390.0);
        assert_eq!(slot_width(Some(sizes), 600.0), 600.0);
        assert_eq!(slot_width(Some(sizes), 1000.0), 500.0);
        assert_eq!(slot_width(Some(sizes), 1920.0), 400.0);
    }

    #[test]
    fn slot_width_reads_min_width_and_and_and_em() {
        let sizes = "(min-width: 40em) and (max-width: 80em) 30rem, (min-width: 80em) 25vw, 100vw";
        assert_eq!(slot_width(Some(sizes), 500.0), 500.0, "below 40em: 100vw");
        assert_eq!(slot_width(Some(sizes), 800.0), 480.0, "between: 30rem");
        assert_eq!(slot_width(Some(sizes), 1600.0), 400.0, "from 80em: 25vw");
    }

    #[test]
    fn slot_width_skips_entries_it_cannot_read() {
        let sizes = "(orientation: portrait) 50vw, calc(100vw - 32px), (max-width: 9999px) 300px";
        assert_eq!(slot_width(Some(sizes), 800.0), 300.0);
        assert_eq!(slot_width(Some("bogus"), 800.0), 800.0, "nothing readable: the viewport");
    }

    #[test]
    fn sizes_and_scale_together_pick_like_a_browser() {
        // A two-column gallery on a 1280px desktop at 2x: each photo is
        // 640px wide and wants 1280 device px.
        let set = widths().width("xl.jpg", 2400);
        let slot = slot_width(Some("(max-width: 700px) 100vw, 50vw"), 1280.0);
        assert_eq!(slot, 640.0);
        assert_eq!(pick_source("", &set, slot, 2.0), "l.jpg");
        // The same page on a 390px phone at 3x: 1170 device px.
        let slot = slot_width(Some("(max-width: 700px) 100vw, 50vw"), 390.0);
        assert_eq!(pick_source("", &set, slot, 3.0), "l.jpg");
        // And at 1x on the phone: 390 device px.
        assert_eq!(pick_source("", &set, slot, 1.0), "s.jpg");
    }
}
