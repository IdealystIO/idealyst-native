//! The set-once flags (spec 3868 §9.5, D-38) name rows that exist, and the
//! table and the rows' types agree.

use mcp_catalog::{is_set_once, lookup_primitive, SET_ONCE_PROPS};

#[test]
fn every_flag_names_a_documented_set_once_row() {
    for &(primitive, prop) in SET_ONCE_PROPS {
        // `test_id` is on every primitive; `code_mode` is a builder method
        // with no row of its own.
        if primitive == "*" || prop == "code_mode" {
            continue;
        }
        let entry = lookup_primitive(primitive).unwrap_or_else(|| panic!("{primitive} has a catalog entry"));
        let row = entry
            .props
            .iter()
            .find(|p| p.name == prop)
            .unwrap_or_else(|| panic!("{primitive} has no `{prop}` row"));
        assert!(row.doc.contains("Set once at mount."), "{primitive}.{prop}: {}", row.doc);
        assert!(!row.type_str.starts_with("impl IntoValue<"), "{primitive}.{prop}: {}", row.type_str);
    }
}

#[test]
fn a_live_prop_is_not_flagged() {
    for (primitive, prop) in [("view", "safe_area"), ("slider", "max"), ("overlay", "placement"), ("link", "target")] {
        let entry = lookup_primitive(primitive).expect("entry");
        let row = entry.props.iter().find(|p| p.name == prop).expect("row");
        assert!(row.type_str.starts_with("impl IntoValue<"), "{primitive}.{prop}: {}", row.type_str);
        assert!(!is_set_once(primitive, prop));
    }
    assert!(is_set_once("view", "test_id"));
}
