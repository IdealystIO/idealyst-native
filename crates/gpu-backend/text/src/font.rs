//! Fonts: the face database, variable-font instances, and fallback.
//!
//! A [`Font`] is one face at one point in its design space. Two axes are
//! set from the text's style the way browsers set them:
//! - `wght` from the requested weight (CSS `font-weight`).
//! - `opsz` from the font size in px (CSS `font-optical-sizing: auto`).
//!   Fonts with an optical-size axis (the macOS system font, Inter 4,
//!   Roboto Flex) draw text sizes with wider spacing and looser shapes
//!   than display sizes, so leaving `opsz` at its default makes body text
//!   narrower than web draws it.
//!
//! Instances are keyed by everything that changes glyph shapes or
//! advances ([`FontKey`]), so shaping and rasterizing agree.

use std::collections::HashMap;
use std::sync::Arc;

use fontdb::{Database, Family, Query, Stretch, Style, Weight, ID};
use harfrust::{ShaperData, ShaperInstance};
use skrifa::instance::{Location, Size};
use skrifa::raw::types::Tag;
use skrifa::raw::FontRef;
use skrifa::MetadataProvider;

/// The raw bytes of a font file and the face's index in it.
pub type FaceData = (Arc<dyn AsRef<[u8]> + Send + Sync>, u32);

/// Everything that picks one instance of a face. A face with no `wght`
/// axis keys every weight to 0, and one with no `opsz` axis every size,
/// so a static face is shaped and drawn once.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FontKey {
    pub id: ID,
    /// The `wght` coordinate, or 0 for a face without the axis.
    pub weight: u16,
    /// `f32` bits of the `opsz` coordinate, or 0 for a face without it.
    pub opsz_bits: u32,
}

/// One face at one variation location: what shaping and rasterizing need.
pub struct Font {
    pub key: FontKey,
    data: Arc<dyn AsRef<[u8]> + Send + Sync>,
    index: u32,
    location: Location,
    shaper_data: ShaperData,
    shaper_instance: ShaperInstance,
    /// Font units per em.
    pub units_per_em: f32,
    /// Ascent above the baseline, font units (positive).
    pub ascent: f32,
    /// Descent below the baseline, font units (positive).
    pub descent: f32,
    /// Line gap, font units.
    pub leading: f32,
    /// The face is italic or oblique by design.
    pub italic: bool,
}

impl Font {
    /// The face as a skrifa / harfrust font reference.
    pub fn font_ref(&self) -> FontRef<'_> {
        FontRef::from_index((*self.data).as_ref(), self.index)
            .expect("parsed when the instance was built")
    }

    /// The variation location glyph outlines are drawn at.
    pub fn location(&self) -> &Location {
        &self.location
    }

    pub(crate) fn shaper_data(&self) -> &ShaperData {
        &self.shaper_data
    }

    pub(crate) fn shaper_instance(&self) -> &ShaperInstance {
        &self.shaper_instance
    }

    /// CSS `line-height: normal` at `size` px: ascent + descent + line
    /// gap. skrifa reads them from OS/2 when the face sets
    /// `USE_TYPO_METRICS` and from `hhea` otherwise, the choice browsers
    /// make.
    pub fn normal_line_height(&self, size: f32) -> f32 {
        (self.ascent + self.descent + self.leading) / self.units_per_em * size
    }
}

/// The variable axes of a face that the engine sets, read once per face.
#[derive(Clone, Copy, Default)]
struct Axes {
    wght: Option<(f32, f32)>,
    opsz: Option<(f32, f32)>,
}

const WGHT: Tag = Tag::new(b"wght");
const OPSZ: Tag = Tag::new(b"opsz");

/// Faces tried for a character the chosen face lacks, before every other
/// loaded face is scanned. Emoji fonts lead for emoji (see
/// [`prefers_emoji_font`]), the rest in this order.
const TEXT_FALLBACKS: &[&str] = &[
    "System Font",
    ".SF NS",
    "Helvetica Neue",
    "Segoe UI",
    "Roboto",
    "Noto Sans",
    "DejaVu Sans",
    "PingFang SC",
    "Hiragino Sans",
    "Apple SD Gothic Neo",
    "Microsoft YaHei",
    "Yu Gothic",
    "Malgun Gothic",
    "Noto Sans CJK SC",
    "Noto Sans CJK JP",
    "Source Han Sans",
    "Arial Unicode MS",
    "Menlo",
    "Geneva",
    "Segoe UI Symbol",
];
const EMOJI_FALLBACKS: &[&str] = &[
    "Apple Color Emoji",
    "Segoe UI Emoji",
    "Noto Color Emoji",
    "Noto Emoji",
];
/// Faces never used for fallback: Apple's LastResort draws a box per
/// Unicode block, which is the missing glyph, not a match.
const NEVER_FALLBACK: &[&str] = &["LastResort", ".LastResort"];

/// Characters drawn as color emoji by default (Emoji_Presentation), and
/// the joiners and modifiers that belong to an emoji sequence. A range
/// check, not the full property table: it picks which fallback list
/// leads, and a miss still lands on an emoji font through the scan.
pub fn prefers_emoji_font(c: char) -> bool {
    matches!(c as u32,
        0x1F000..=0x1FAFF | 0x2600..=0x27BF | 0x2B00..=0x2BFF | 0xFE0F | 0x200D)
}

/// The face database plus everything derived from it: parsed instances,
/// coverage and fallback answers.
pub struct FontSystem {
    db: Database,
    data: HashMap<ID, Option<FaceData>>,
    axes: HashMap<ID, Axes>,
    fonts: HashMap<FontKey, Option<Arc<Font>>>,
    fallback: HashMap<(char, u16, Style), Option<ID>>,
    pub(crate) plans: crate::layout::PlanCache,
}

impl Default for FontSystem {
    fn default() -> Self {
        Self::new()
    }
}

impl FontSystem {
    /// A font system over the platform's installed fonts.
    pub fn new() -> Self {
        let mut db = Database::new();
        db.load_system_fonts();
        Self::new_with_db(db)
    }

    /// A font system over `db` as given.
    pub fn new_with_db(db: Database) -> Self {
        Self {
            db,
            data: HashMap::new(),
            axes: HashMap::new(),
            fonts: HashMap::new(),
            fallback: HashMap::new(),
            plans: crate::layout::PlanCache::new(),
        }
    }

    pub fn db(&self) -> &Database {
        &self.db
    }

    /// The database, to load or configure faces. Forgets every fallback
    /// answer, since a new face may cover what nothing did.
    pub fn db_mut(&mut self) -> &mut Database {
        self.fallback.clear();
        &mut self.db
    }

    /// Load a font file's faces and return their ids, to alias
    /// ([`Self::alias_face`]) or remove ([`Self::remove_face`]) later.
    pub fn load_font(&mut self, data: Vec<u8>) -> Vec<ID> {
        self.fallback.clear();
        self.db.load_font_source(fontdb::Source::Binary(Arc::new(data))).into_iter().collect()
    }

    /// Add a copy of face `id` known only as `family`, at `weight` and
    /// `style`, and return its id: how a declared typeface's name finds a
    /// font whose own family name differs (a file named "Inter Display"
    /// declared as "Brand"). The copy shares the face's bytes. Matching
    /// then picks among the family's copies by the declared weight and
    /// style, as the native font registries do. `None` when `id` is gone.
    pub fn alias_face(&mut self, id: ID, family: &str, weight: Weight, style: Style) -> Option<ID> {
        let mut info = self.db.face(id)?.clone();
        info.families = vec![(family.to_string(), fontdb::Language::English_UnitedStates)];
        info.weight = weight;
        info.style = style;
        self.fallback.clear();
        Some(self.db.push_face_info(info))
    }

    /// Remove face `id` and everything cached for it. Ids are versioned,
    /// so a later face never reuses this one's; anything a caller still
    /// holds keyed by it (a glyph atlas cell) is only unused, never wrong.
    pub fn remove_face(&mut self, id: ID) {
        self.db.remove_face(id);
        self.data.remove(&id);
        self.axes.remove(&id);
        self.fonts.retain(|key, _| key.id != id);
        self.plans.forget(id);
        self.fallback.clear();
    }

    /// The face CSS font matching picks for `family` at `weight` and
    /// `style`: the family's nearest weight and style, never another
    /// family's.
    pub fn query(&self, family: &Family<'_>, weight: Weight, style: Style) -> Option<ID> {
        self.db.query(&Query {
            families: &[*family],
            weight,
            stretch: Stretch::Normal,
            style,
        })
    }

    fn face_data(&mut self, id: ID) -> Option<FaceData> {
        if let Some(d) = self.data.get(&id) {
            return d.clone();
        }
        // SAFETY: fontdb maps the file read-only. A font file changed or
        // removed while mapped is the hazard memmap documents; fontdb and
        // every text stack built on it accept it for system fonts.
        let d = unsafe { self.db.make_shared_face_data(id) };
        self.data.insert(id, d.clone());
        d
    }

    fn axes(&mut self, id: ID) -> Axes {
        if let Some(a) = self.axes.get(&id) {
            return *a;
        }
        let axes = self
            .face_data(id)
            .and_then(|(data, index)| {
                let font = FontRef::from_index((*data).as_ref(), index).ok()?;
                let mut axes = Axes::default();
                for axis in font.axes().iter() {
                    let range = (axis.min_value(), axis.max_value());
                    if axis.tag() == WGHT {
                        axes.wght = Some(range);
                    } else if axis.tag() == OPSZ {
                        axes.opsz = Some(range);
                    }
                }
                Some(axes)
            })
            .unwrap_or_default();
        self.axes.insert(id, axes);
        axes
    }

    /// The instance key for face `id` drawn at `weight` and `size` px.
    pub fn key(&mut self, id: ID, weight: Weight, size: f32) -> FontKey {
        let axes = self.axes(id);
        let weight = match axes.wght {
            Some((lo, hi)) => (weight.0 as f32).clamp(lo, hi).round() as u16,
            None => 0,
        };
        let opsz_bits = match axes.opsz {
            Some((lo, hi)) if size > 0.0 => size.clamp(lo, hi).to_bits(),
            _ => 0,
        };
        FontKey {
            id,
            weight,
            opsz_bits,
        }
    }

    /// Face `id` at `weight`, `size` px.
    pub fn font(&mut self, id: ID, weight: Weight, size: f32) -> Option<Arc<Font>> {
        let key = self.key(id, weight, size);
        self.font_for_key(key)
    }

    /// The instance `key` names (as [`Self::key`] made it).
    pub fn font_for_key(&mut self, key: FontKey) -> Option<Arc<Font>> {
        if let Some(f) = self.fonts.get(&key) {
            return f.clone();
        }
        let font = self.build_font(key).map(Arc::new);
        self.fonts.insert(key, font.clone());
        font
    }

    fn build_font(&mut self, key: FontKey) -> Option<Font> {
        let (data, index) = self.face_data(key.id)?;
        let axes = self.axes(key.id);
        let italic = self
            .db
            .face(key.id)
            .is_some_and(|f| f.style != Style::Normal);
        let font_ref = FontRef::from_index((*data).as_ref(), index).ok()?;
        let mut settings = Vec::new();
        if axes.wght.is_some() {
            settings.push((WGHT, key.weight as f32));
        }
        if axes.opsz.is_some() {
            settings.push((OPSZ, f32::from_bits(key.opsz_bits)));
        }
        let location = font_ref.axes().location(settings.iter().copied());
        let metrics = font_ref.metrics(Size::unscaled(), &location);
        let shaper_instance =
            ShaperInstance::from_coords(&font_ref, location.coords().iter().copied());
        let shaper_data = ShaperData::new(&font_ref);
        Some(Font {
            key,
            units_per_em: metrics.units_per_em.max(1) as f32,
            ascent: metrics.ascent,
            descent: -metrics.descent,
            leading: metrics.leading,
            italic,
            location,
            shaper_data,
            shaper_instance,
            data,
            index,
        })
    }

    /// Whether face `id` has a glyph for `c`.
    pub fn covers(&mut self, id: ID, c: char) -> bool {
        let Some((data, index)) = self.face_data(id) else {
            return false;
        };
        FontRef::from_index((*data).as_ref(), index)
            .ok()
            .and_then(|f| f.charmap().map(c))
            .is_some_and(|g| g.to_u32() != 0)
    }

    /// The face to draw `c` with when the chosen face lacks it: the
    /// fallback lists first, then any loaded face that has it, nearest
    /// `weight` and `style` within each family. `None` when no face has
    /// it (the chosen face then draws its missing glyph).
    pub fn fallback_face(&mut self, c: char, weight: Weight, style: Style) -> Option<ID> {
        let cache_key = (c, weight.0, style);
        if let Some(hit) = self.fallback.get(&cache_key) {
            return *hit;
        }
        let lists: [&[&str]; 2] = if prefers_emoji_font(c) {
            [EMOJI_FALLBACKS, TEXT_FALLBACKS]
        } else {
            [TEXT_FALLBACKS, EMOJI_FALLBACKS]
        };
        let mut found = None;
        'lists: for list in lists {
            for name in list {
                if let Some(id) = self.query(&Family::Name(name), weight, style) {
                    if self.covers(id, c) {
                        found = Some(id);
                        break 'lists;
                    }
                }
            }
        }
        if found.is_none() {
            let candidates: Vec<(ID, String)> = self
                .db
                .faces()
                .map(|f| {
                    (
                        f.id,
                        f.families
                            .first()
                            .map(|(n, _)| n.clone())
                            .unwrap_or_default(),
                    )
                })
                .collect();
            for (id, family) in candidates {
                if NEVER_FALLBACK.contains(&family.as_str()) || !self.covers(id, c) {
                    continue;
                }
                // Same family, nearest weight and style.
                found = self
                    .query(&Family::Name(&family), weight, style)
                    .filter(|&f| self.covers(f, c))
                    .or(Some(id));
                break;
            }
        }
        self.fallback.insert(cache_key, found);
        found
    }
}
