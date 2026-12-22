//! The style properties' value shapes, as the lowering reads them.
//!
//! A sheet rule's Rust value means different things by property: `8.0` is
//! `{"px": 8}` on `width` and `{"number": 8}` on `opacity`. The framework
//! manifest (`design-manifest`) traces every property's shape from the
//! framework, but generating it links the runtime, far too much for a proc
//! macro. So the part the lowering needs (every style property's shape,
//! the named types those reach, the states, the breakpoints and whether
//! arms may hold breakpoints) is checked in as `style_shapes.json`, read
//! once per process, and `tests::style_shapes_match_the_manifest` fails
//! when it drifts from `design_manifest::generate()` (rerun that test with
//! `UPDATE_STYLE_SHAPES=1` to rewrite it). A property or `Length` unit the
//! framework adds is therefore refused, not mislowered, until the table
//! is regenerated.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use design_manifest::{Shape, TypeSchema};
use serde_json::Value as Json;

/// The checked-in table.
pub const TABLE: &str = include_str!("style_shapes.json");

pub struct Shapes {
    pub properties: BTreeMap<String, Shape>,
    pub types: BTreeMap<String, TypeSchema>,
    pub states: Vec<String>,
    pub breakpoints: Vec<String>,
    pub arm_breakpoints: bool,
}

impl Shapes {
    /// The table, parsed once.
    pub fn get() -> &'static Shapes {
        static SHAPES: OnceLock<Shapes> = OnceLock::new();
        SHAPES.get_or_init(|| Shapes::parse(TABLE).expect("style_shapes.json is the table this crate wrote"))
    }

    pub fn parse(text: &str) -> Result<Shapes, String> {
        let v: Json = serde_json::from_str(text).map_err(|e| e.to_string())?;
        let de = |key: &str| v.get(key).cloned().ok_or_else(|| format!("no `{key}`"));
        Ok(Shapes {
            properties: serde_json::from_value(de("properties")?).map_err(|e| e.to_string())?,
            types: serde_json::from_value(de("types")?).map_err(|e| e.to_string())?,
            states: serde_json::from_value(de("states")?).map_err(|e| e.to_string())?,
            breakpoints: serde_json::from_value(de("breakpoints")?).map_err(|e| e.to_string())?,
            arm_breakpoints: de("arm_breakpoints")?.as_bool().ok_or("`arm_breakpoints` is a bool")?,
        })
    }

    /// The table's JSON for `manifest`: what `style_shapes.json` must hold.
    #[cfg(test)]
    pub fn table_of(manifest: &design_manifest::Manifest) -> Json {
        let mut properties = serde_json::Map::new();
        let mut types = BTreeMap::new();
        for p in &manifest.style.properties {
            properties.insert(p.name.clone(), serde_json::to_value(&p.value).expect("a shape serialises"));
            reach(&p.value, manifest, &mut types);
        }
        serde_json::json!({
            "properties": properties,
            "types": types,
            "states": manifest.style.states,
            "breakpoints": manifest.style.breakpoints,
            "arm_breakpoints": manifest.features.arm_breakpoints,
        })
    }
}

/// Every named type `shape` reaches, into `out`.
#[cfg(test)]
fn reach(shape: &Shape, m: &design_manifest::Manifest, out: &mut BTreeMap<String, Json>) {
    match shape {
        Shape::Tokenized { of } | Shape::Option { of } | Shape::List { of } => reach(of, m, out),
        Shape::Tuple { items } => items.iter().for_each(|s| reach(s, m, out)),
        Shape::Map { key, value } => {
            reach(key, m, out);
            reach(value, m, out);
        }
        Shape::Named { name } => {
            if out.contains_key(name) {
                return;
            }
            let Some(schema) = m.types.get(name) else { return };
            out.insert(name.clone(), serde_json::to_value(schema).expect("a schema serialises"));
            match schema {
                TypeSchema::Enum { variants } => {
                    for v in variants {
                        match &v.payload {
                            design_manifest::Payload::Unit => {}
                            design_manifest::Payload::Newtype { of } => reach(of, m, out),
                            design_manifest::Payload::Tuple { items } => items.iter().for_each(|s| reach(s, m, out)),
                            design_manifest::Payload::Struct { fields } => fields.iter().for_each(|f| reach(&f.shape, m, out)),
                        }
                    }
                }
                TypeSchema::Struct { fields } => fields.iter().for_each(|f| reach(&f.shape, m, out)),
                TypeSchema::TupleStruct { items } => items.iter().for_each(|s| reach(s, m, out)),
                TypeSchema::Newtype { of } => reach(of, m, out),
                TypeSchema::Flags { .. } => {}
            }
        }
        _ => {}
    }
}
