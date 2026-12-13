//! Prop values as `ui!` code, from the prop types themselves: each value
//! goes through its field's `PropControl::value_code` and `imports`, the
//! same speller the docs page's Usage snippet uses. The generator never
//! keeps a table of spellings, so a new component library is supported
//! the day it compiles.

use std::cell::RefCell;
use std::rc::Rc;

use design_model::{ControlValue, Vocabulary};
use serde::{Deserialize, Serialize};

/// One value to spell.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SpellItem {
    /// The component path (`idea_ui::Button`).
    pub component: String,
    pub prop: String,
    pub value: ControlValue,
}

/// A value spelled.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Spelled {
    /// The `ui!` prop code, `None` when the type can't spell it.
    pub code: Option<String>,
    /// The paths it needs in scope, each the item's defining path.
    pub imports: Vec<String>,
}

/// Spell every item, in order. Runs in a render world, as previews do (a
/// preview reads its initial values when built, which mints the signals
/// a signal-typed default holds).
pub fn spell(vocab: &Vocabulary, items: &[SpellItem]) -> Result<Vec<Spelled>, String> {
    let vocab = vocab.clone();
    let items = items.to_vec();
    std::thread::Builder::new()
        .stack_size(16 << 20)
        .spawn(move || {
            let out: Rc<RefCell<Result<Vec<Spelled>, String>>> = Rc::new(RefCell::new(Ok(Vec::new())));
            let result = out.clone();
            backend_ssr::newcore::render_path_with("/", |_| {}, move || {
                *result.borrow_mut() = items.iter().map(|item| spell_one(&vocab, item)).collect();
                runtime_core::fragment(Vec::new())
            });
            out.replace(Ok(Vec::new()))
        })
        .expect("spawn a spell thread")
        .join()
        .map_err(|_| "spelling panicked".to_string())?
}

fn spell_one(vocab: &Vocabulary, item: &SpellItem) -> Result<Spelled, String> {
    let spec = vocab.component(&item.component).ok_or_else(|| format!("no component `{}`", item.component))?;
    let preview = runtime_core::previews::preview_fn(&spec.module_path, &spec.name)
        .ok_or_else(|| format!("`{}` has no preview in this host", item.component))?();
    let index = preview
        .fields
        .iter()
        .position(|f| f.name == item.prop)
        .ok_or_else(|| format!("{} has no prop `{}`", spec.name, item.prop))?;
    let value = crate::render::runtime_value(&item.value);
    Ok(Spelled { code: preview.code(index, &value), imports: preview.imports(index, &value) })
}
