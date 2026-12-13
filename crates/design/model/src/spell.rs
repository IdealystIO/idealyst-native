//! The spelling request a code generator sends the preview host: a prop
//! value as the preview layer's [`ControlValue`], answered with `ui!` code
//! and the imports it needs (each the item's defining path).

use serde::{Deserialize, Serialize};

use crate::vocab::ControlValue;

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
