//! Declared typefaces on the GPU engine (`AssetOps::register_typeface`):
//! a style's `font_family` finds the declared faces by the declared name,
//! whatever the font file calls itself, falls back to the declared generic
//! when the faces never loaded, and both typefaces and font assets can be
//! released. Answered through `TextOps::font_metrics`, which resolves a
//! family the way a laid-out `text` does; no GPU.

use std::rc::Rc;

use render_wgpu::{NativeSkin, WgpuBackend};
use runtime_shared::assets::{SystemFallback, Typeface, TypefaceFace, TypefaceId};
use runtime_shared::{AssetId, AssetSource, AssetTag, ColorScheme, FontFamily, FontSpec, FontStyle, FontWeight, Platform};
use runtime_vocabulary::caps::{AssetOps, TextOps};

/// The engine's bundled JetBrains Mono subset: its own family name is
/// "JetBrains Mono NL", and it is fixed-pitch, so a face that resolved to
/// it is easy to tell from the sans-serif default.
const MONO: AssetSource = AssetSource::Embedded { bytes: include_bytes!("../assets/fonts/JetBrainsMonoNL-Regular-subset.ttf"), extension: "ttf" };
const MONO_ID: AssetId = AssetId(0xB4A9D);
const FACES: &[TypefaceFace] =
    &[TypefaceFace { weight: FontWeight::Normal, style: FontStyle::Normal, asset: MONO_ID, source: MONO }];
const BRAND: Typeface =
    Typeface { id: TypefaceId(1), family_name: "Brand", faces: FACES, fallback: SystemFallback::SansSerif };

fn backend() -> (render_wgpu::Host, Rc<std::cell::RefCell<WgpuBackend>>) {
    let host = render_wgpu::Host::new(Rc::new(NativeSkin::new(Platform::MacOs)), ColorScheme::Light);
    let backend = host.backend().clone();
    (host, backend)
}

fn resolved(b: &WgpuBackend, family: FontFamily) -> (String, bool) {
    let m = b.font_metrics(&FontSpec { family, size: 16.0, ..FontSpec::default() }).expect("a face resolved");
    (m.resolved_family, m.monospace)
}

fn register(b: &mut WgpuBackend, t: &Typeface) {
    for f in t.faces {
        b.register_asset(f.asset, AssetTag::Font, &f.source);
    }
    b.register_typeface(t.id, t.family_name, t.faces, t.fallback);
}

/// `register_typeface` was the trait's no-op on the GPU engine, and text
/// resolved a typeface by its declared family name among the loaded
/// fonts' own names. A font whose file names another family ("JetBrains
/// Mono NL" declared as "Brand") matched nothing, and the text drew in
/// the system sans-serif. The declared name now finds the declared face.
#[test]
fn regression_gpu_typeface_name_unlike_the_fonts_fell_back_to_system() {
    let (_host, backend) = backend();
    register(&mut backend.borrow_mut(), &BRAND);
    assert_eq!(
        resolved(&backend.borrow(), FontFamily::Typeface(BRAND)),
        ("Brand".to_string(), true),
        "the declared name resolves to the declared (fixed-pitch) face"
    );
}

/// `unregister_typeface` was a no-op too: a released typeface kept
/// resolving. Now its name stops finding its faces (the text takes its
/// fallback), and `unregister_asset` takes the font's faces out of the
/// database, so a typeface registered again before the bytes return falls
/// back as well.
#[test]
fn typefaces_and_their_fonts_are_released() {
    let (_host, backend) = backend();
    let mut b = backend.borrow_mut();
    register(&mut b, &BRAND);
    b.unregister_typeface(BRAND.id);
    let (family, mono) = resolved(&b, FontFamily::Typeface(BRAND));
    assert!(family != "Brand" && !mono, "released: the sans-serif fallback, got {family:?}");

    b.register_typeface(BRAND.id, BRAND.family_name, BRAND.faces, BRAND.fallback);
    assert_eq!(resolved(&b, FontFamily::Typeface(BRAND)).0, "Brand", "registered again over the loaded asset");
    b.unregister_asset(MONO_ID, AssetTag::Font);
    let (family, mono) = resolved(&b, FontFamily::Typeface(BRAND));
    assert!(family != "Brand" && !mono, "the font asset is gone, and its aliases with it, got {family:?}");
}

/// A typeface whose faces never loaded draws in its declared fallback
/// role, as the native backends' `SystemFallback` path does, not always in
/// the sans-serif default.
#[test]
fn a_typeface_without_faces_takes_its_declared_fallback() {
    const MISSING: &[TypefaceFace] = &[TypefaceFace {
        weight: FontWeight::Normal,
        style: FontStyle::Normal,
        asset: AssetId(0xDEAD),
        source: AssetSource::Remote { url: "https://fonts.invalid/missing.ttf" },
    }];
    const CODE: Typeface =
        Typeface { id: TypefaceId(2), family_name: "Code", faces: MISSING, fallback: SystemFallback::Monospace };
    let (_host, backend) = backend();
    let mut b = backend.borrow_mut();
    register(&mut b, &CODE);
    let (_, mono) = resolved(&b, FontFamily::Typeface(CODE));
    assert!(mono, "the monospace fallback");
}
