//! BR-4: a chart, and the renderer it needs, are fetched when a page shows
//! one. On web, an example that isn't lazy would put both in the first
//! download, and one that doesn't bring the renderer would draw nothing.

#[test]
fn every_chart_is_lazy_and_brings_its_renderer() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/examples");
    let read = |file: &std::path::Path| std::fs::read_to_string(file).unwrap();
    let list = read(&dir.join("mod.rs"));
    let mut charts = 0;
    for entry in std::fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        let text = read(&path);
        if !text.contains("Chart(spec") && !text.contains("Chart(\n") {
            continue;
        }
        charts += 1;
        let name = path.file_stem().unwrap().to_str().unwrap();
        assert!(text.contains("#[component(lazy)]"), "{name}.rs isn't lazy");
        assert!(list.contains(&format!("lazy_example!({name}::")), "{name} has no lazy_example! in mod.rs");
        assert!(
            text.contains("Plot {") || text.contains("canvas_native::register_from_chunk()"),
            "{name}.rs doesn't bring a renderer"
        );
    }
    assert_eq!(charts, list.matches("lazy_example!(").count(), "every lazy example here is a chart");
}
