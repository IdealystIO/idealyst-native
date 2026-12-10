//! Text for the GPU backend, CPU side: fonts, shaping, line layout and
//! glyph images. `render-wgpu` draws the images from its own atlas.
//!
//! - [`FontSystem`]: the face database, variable-font instances (weight
//!   and optical size set from the style) and character fallback.
//! - [`Buffer`]: text in styled spans, shaped and broken into lines.
//! - [`render_glyph`]: one glyph's image, for a [`GlyphKey`] a laid-out
//!   glyph gives through [`LayoutGlyph::physical`].

mod color;
mod font;
mod layout;
mod raster;

pub use font::{prefers_emoji_font, FaceData, Font, FontKey, FontSystem};
pub use layout::{
    subpixel_bin, Align, Attrs, Buffer, CaretPos, Color, GlyphKey, LayoutGlyph, LayoutRun, Metrics,
    PhysicalGlyph, Wrap,
};
pub use raster::{render_glyph, Content, GlyphImage};

pub use fontdb;
pub use fontdb::{Family, Stretch, Style, Weight};
