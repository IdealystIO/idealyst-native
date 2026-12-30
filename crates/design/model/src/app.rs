//! An app's navigator kind, shared with the format-3 app file
//! ([`crate::v3::app`]).

use serde::{Deserialize, Serialize};

/// How an app's routes replace one another.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Navigator {
    Swap,
    Stack,
}
