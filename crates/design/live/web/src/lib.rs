//! What the web twin and its fixture check share: the settings model, the
//! components it uses, and the vocabulary of just those, committed (a web
//! test can't build the catalog the vocabulary comes from).

use design_live::Palette;
use design_model::{Model, Vocabulary};
use runtime_vocabulary::ComponentSet;

/// The components the settings screen uses, by public path.
pub const COMPONENTS: &[&str] = &[
    "idea_ui::Button",
    "idea_ui::Field",
    "idea_ui::Stack",
    "idea_ui::Switch",
    "idea_ui::Typography",
    "idea_ui_layout::Dialog",
    "idea_ui_layout::FieldGrid",
    "idea_ui_layout::Page",
    "idea_ui_layout::PageHeader",
    "idea_ui_layout::Section",
];

/// The committed vocabulary of [`COMPONENTS`] (`tests/vocabulary.rs` keeps
/// it in step with the kit).
pub const VOCABULARY: &str = include_str!("../tests/settings.vocabulary.json");

/// design-host's settings fixture.
pub fn model() -> Model {
    Model::load(include_str!("../../../host/tests/fixtures/settings_kit.screen.json")).expect("the fixture loads")
}

/// The kit as a palette, over the committed vocabulary.
pub fn palette() -> Palette {
    Palette::new(ComponentSet::crates(["idea_ui", "idea_ui_layout"]), Vocabulary::parse(VOCABULARY).expect("the vocabulary parses"))
}

/// `full` with only [`COMPONENTS`] kept: what the fixture commits.
pub fn trimmed(mut full: Vocabulary) -> Vocabulary {
    full.components.retain(|c| COMPONENTS.contains(&c.path.as_str()));
    full
}
