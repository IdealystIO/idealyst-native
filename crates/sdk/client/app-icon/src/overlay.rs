//! The badge Windows shows: a small icon laid over the taskbar button. The
//! platform draws no badge of its own for a desktop app, so the crate draws
//! a red disk and the count in white, as the macOS dock does.
//!
//! The pixels are composed here, with no platform call, so they can be
//! tested anywhere; the Windows leg rasterises the count's glyphs with GDI
//! and hands their coverage in.

/// The disk's red, the macOS dock badge's.
const DISK: [u8; 3] = [0xFF, 0x3B, 0x30];
const TEXT: [u8; 3] = [0xFF, 0xFF, 0xFF];

/// A `size × size` RGBA image (not premultiplied): a red disk filling it, with
/// white laid over it by `text_coverage` (one byte a pixel, 0 to 255, the
/// count's glyphs), or no text for a dot.
pub(crate) fn compose(size: u32, text_coverage: Option<&[u8]>) -> Vec<u8> {
    let n = size as usize;
    if let Some(c) = text_coverage {
        assert_eq!(c.len(), n * n, "one coverage byte a pixel");
    }
    let radius = size as f32 / 2.0;
    let mut out = vec![0u8; n * n * 4];
    for y in 0..n {
        for x in 0..n {
            // Distance from the pixel's centre to the disk's, anti-aliased
            // over one pixel at the edge.
            let dx = x as f32 + 0.5 - radius;
            let dy = y as f32 + 0.5 - radius;
            let alpha = (radius - (dx * dx + dy * dy).sqrt() + 0.5).clamp(0.0, 1.0);
            if alpha == 0.0 {
                continue;
            }
            let t = text_coverage.map_or(0.0, |c| f32::from(c[y * n + x]) / 255.0);
            let px = &mut out[(y * n + x) * 4..][..4];
            for ch in 0..3 {
                px[ch] = (f32::from(DISK[ch]) * (1.0 - t) + f32::from(TEXT[ch]) * t).round() as u8;
            }
            px[3] = (alpha * 255.0).round() as u8;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn px(img: &[u8], size: usize, x: usize, y: usize) -> &[u8] {
        &img[(y * size + x) * 4..][..4]
    }

    #[test]
    fn a_dot_is_an_opaque_red_disk_with_clear_corners() {
        let img = compose(16, None);
        assert_eq!(px(&img, 16, 8, 8), [0xFF, 0x3B, 0x30, 255]);
        assert_eq!(px(&img, 16, 0, 0)[3], 0, "corners are clear");
        let edge = px(&img, 16, 0, 8)[3];
        assert!(edge > 0 && edge < 255, "the edge is anti-aliased, got {edge}");
    }

    #[test]
    fn covered_pixels_turn_white_and_keep_the_disk_alpha() {
        let mut coverage = vec![0u8; 16 * 16];
        coverage[8 * 16 + 8] = 255;
        coverage[8 * 16 + 7] = 128;
        let img = compose(16, Some(&coverage));
        assert_eq!(px(&img, 16, 8, 8), [255, 255, 255, 255]);
        let half = px(&img, 16, 7, 8);
        assert!(half[1] > 0x3B && half[1] < 255, "half coverage blends, got {half:?}");
        assert_eq!(px(&img, 16, 0, 0), [0, 0, 0, 0], "text outside the disk stays clear");
    }
}
