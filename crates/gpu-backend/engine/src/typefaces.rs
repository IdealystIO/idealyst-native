//! Declared typefaces (`AssetOps::register_typeface`) in the shaper's font
//! database.
//!
//! A typeface names its family (`Typeface::family_name`, what a style's
//! `font_family` resolves by) and lists its faces, each a font asset with a
//! declared weight and style. The font file's own family name can be
//! anything ("Inter Display" declared as "Brand"), so loading the bytes is
//! not enough: a lookup by the declared name would find nothing and fall
//! back to the system font. Each declared face is therefore added to the
//! database again under the declared name, at the declared weight and style
//! (`FontSystem::alias_face`), the way the native font registries map a
//! declared family to the registered faces.
//!
//! The asset and the typeface can arrive in either order: the shell's
//! fetch of a served font (the web host) lands after `register_typeface`,
//! so a face whose bytes are not loaded yet is aliased when they arrive.
//! `unregister_typeface` removes the aliases; `unregister_asset` removes
//! the font's faces and every alias made from them.

use std::collections::HashMap;

use render_text::fontdb::{Style, Weight, ID};
use render_text::FontSystem;
use runtime_shared::assets::{SystemFallback, Typeface, TypefaceFace, TypefaceId};
use runtime_shared::AssetId;

use crate::text::{font_style_to_attrs, font_weight_to_attrs};

struct Family {
    name: String,
    faces: Vec<(Weight, Style, AssetId)>,
    /// The aliases made so far: which asset each came from.
    aliases: Vec<(AssetId, ID)>,
}

/// The engine's font assets and typefaces.
#[derive(Default)]
pub(crate) struct Typefaces {
    /// The faces each loaded font asset added.
    assets: HashMap<AssetId, Vec<ID>>,
    families: HashMap<TypefaceId, Family>,
    /// Served fonts the shell fetches, by URL: which asset each is.
    urls: HashMap<String, AssetId>,
}

impl Typefaces {
    /// A font asset's bytes arrived: load them, replacing what an earlier
    /// load of the same asset added (a hot reload), and alias them for
    /// every typeface that declares them.
    pub(crate) fn load_asset(&mut self, fs: &mut FontSystem, asset: AssetId, bytes: Vec<u8>) {
        self.unload_asset(fs, asset);
        let ids = fs.load_font(bytes);
        self.assets.insert(asset, ids);
        for family in self.families.values_mut() {
            alias(fs, &self.assets, family, Some(asset));
        }
    }

    /// Remove an asset's faces and every alias made from them.
    pub(crate) fn unload_asset(&mut self, fs: &mut FontSystem, asset: AssetId) {
        for family in self.families.values_mut() {
            family.aliases.retain(|&(from, id)| {
                let keep = from != asset;
                if !keep {
                    fs.remove_face(id);
                }
                keep
            });
        }
        for id in self.assets.remove(&asset).unwrap_or_default() {
            fs.remove_face(id);
        }
    }

    /// The shell will fetch `url` for `asset` and hand the bytes to
    /// [`Self::load_url`].
    pub(crate) fn expect_url(&mut self, url: String, asset: AssetId) {
        self.urls.insert(url, asset);
    }

    /// Bytes the shell fetched from `url`. Handed back when no asset
    /// was registered there, for the caller to load as an anonymous font.
    pub(crate) fn load_url(&mut self, fs: &mut FontSystem, url: &str, bytes: Vec<u8>) -> Result<(), Vec<u8>> {
        match self.urls.get(url).copied() {
            Some(asset) => {
                self.load_asset(fs, asset, bytes);
                Ok(())
            }
            None => Err(bytes),
        }
    }

    /// Declare a typeface, replacing one registered under the same id.
    pub(crate) fn register(&mut self, fs: &mut FontSystem, id: TypefaceId, name: &str, faces: &[TypefaceFace]) {
        self.unregister(fs, id);
        let mut family = Family {
            name: name.to_string(),
            faces: faces.iter().map(|f| (font_weight_to_attrs(f.weight), font_style_to_attrs(f.style), f.asset)).collect(),
            aliases: Vec::new(),
        };
        alias(fs, &self.assets, &mut family, None);
        self.families.insert(id, family);
    }

    /// Release a typeface: its name no longer finds its faces. The font
    /// assets stay loaded until they are unregistered themselves.
    pub(crate) fn unregister(&mut self, fs: &mut FontSystem, id: TypefaceId) {
        if let Some(family) = self.families.remove(&id) {
            for (_, alias) in family.aliases {
                fs.remove_face(alias);
            }
        }
    }
}

/// Alias `family`'s faces whose asset is loaded (only `asset`'s, when
/// given). A font collection's first face stands for the asset.
fn alias(fs: &mut FontSystem, assets: &HashMap<AssetId, Vec<ID>>, family: &mut Family, only: Option<AssetId>) {
    for &(weight, style, asset) in &family.faces {
        if only.is_some_and(|a| a != asset) {
            continue;
        }
        let Some(&face) = assets.get(&asset).and_then(|ids| ids.first()) else {
            continue;
        };
        if let Some(id) = fs.alias_face(face, &family.name, weight, style) {
            family.aliases.push((asset, id));
        }
    }
}

/// The font stack a typeface resolves through: its family name, then the
/// generic its declared fallback names, so text whose faces never loaded
/// draws in that role (serif, monospace) as on the native backends, not
/// always in the sans-serif default.
pub(crate) fn stack(t: &Typeface) -> String {
    let generic = match t.fallback {
        SystemFallback::Serif => ", serif",
        SystemFallback::SansSerif => ", sans-serif",
        SystemFallback::Monospace => ", monospace",
        SystemFallback::None => "",
    };
    format!("\"{}\"{generic}", t.family_name)
}
