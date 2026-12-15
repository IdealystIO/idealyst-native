use design_mcp::guide::read;

#[test]
fn settings_and_collection_advice() {
    for (slug, word) in [
        ("settings_form", "Save profile"),
        ("collection_states", "ListStates"),
    ] {
        let source = read("recipe", Some(slug), None).unwrap();
        assert!(source.contains(word));
        assert!(read("recipe", None, None).unwrap().contains(slug));
    }
    assert!(read("skill", Some("states"), None)
        .unwrap()
        .contains("ListStates"));
    assert!(read("search", None, Some("ListStates"))
        .unwrap()
        .contains("collection_states"));
    assert!(read("search", None, Some("failed-state"))
        .unwrap()
        .contains("rule failed-state"));
    for kind in ["skill", "recipe", "rule"] {
        assert!(read(kind, Some("unknown_entry"), None).is_err());
    }
    assert!(read("search", None, None).is_err());
}

#[test]
fn packaged_rules_match_layout_kit() {
    let kit = include_str!("../../../ui/idea-ui-layout/RULES.md");
    assert_eq!(include_str!("../../mcp/RULES.md"), kit);
    for name in kit.lines().filter_map(|l| l.strip_prefix("### ")) {
        let body = read("rule", Some(name.trim()), None).unwrap();
        assert!(!body.is_empty() && !body.contains("\n### "));
    }
}
