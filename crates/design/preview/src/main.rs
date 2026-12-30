#[cfg(target_arch = "wasm32")]
idealyst::entry!(design_preview);

/// Build the release vocabulary from the same kit linked into the app.
#[cfg(not(target_arch = "wasm32"))]
fn main() {
    use idea_ui_nav as _;
    let mut vocab = design_host::vocabulary::build("");
    vocab
        .components
        .retain(|c| c.tier == design_model::Tier::Kit);
    vocab
        .crates
        .insert("idea_ui".into(), design_model::stock::KIT.into());
    assert!(!vocab.components.is_empty());
    vocab.source = design_preview::stock::kit();
    assert_eq!(vocab.icons.len(), icons_lucide::ALL.len());
    println!("{}", serde_json::to_string(&vocab).unwrap());
}
