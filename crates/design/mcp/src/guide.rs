//! The advice library stays available without a project host build.
use mcp_design_server::content;

// Cargo packages only files under this crate. The fixture checks this
// packaged copy against the layout kit's source.
const RULES: &str = include_str!("../RULES.md");

fn rules() -> impl Iterator<Item = (&'static str, &'static str)> {
    RULES.split("\n### ").skip(1).filter_map(|entry| {
        let (name, body) = entry.split_once('\n')?;
        Some((name.trim(), body.split("\n## ").next()?.trim()))
    })
}

/// List or read advice by slug. Search includes the kit's named rules.
pub fn read(kind: &str, name: Option<&str>, query: Option<&str>) -> Result<String, String> {
    let filter = query.unwrap_or("").trim().to_lowercase();
    let matches = |s: &str| s.to_lowercase().contains(&filter);
    if kind == "search" {
        if filter.is_empty() {
            return Err("search needs a query".into());
        }
        let mut hits: Vec<_> = content::search(&filter, 10)
            .into_iter()
            .map(|h| format!("{} {} · {}\n{}", h.kind, h.name, h.label, h.snippet))
            .collect();
        for (slug, body) in rules()
            .filter(|(slug, body)| {
                let entry = format!("{slug} {body}").to_lowercase();
                filter.split_whitespace().all(|w| entry.contains(w))
            })
            .take(6)
        {
            hits.push(format!(
                "rule {slug} · {}",
                body.lines().next().unwrap_or_default()
            ));
        }
        return Ok(if hits.is_empty() {
            "No matches".into()
        } else {
            hits.join("\n\n")
        });
    }
    if let Some(slug) = name {
        let entry = match kind {
            "skill" => content::skill(slug).map(|s| s.body),
            "recipe" => content::recipe(slug).map(|r| r.source),
            "rule" => rules().find(|(n, _)| *n == slug).map(|(_, body)| body),
            _ => return Err("choose skill, recipe, rule or search".into()),
        };
        return entry.map(String::from).ok_or_else(|| {
            format!("unknown {kind} `{slug}`. Omit name to list available entries.")
        });
    }
    let lines: Vec<_> = match kind {
        "skill" => content::skills()
            .iter()
            .map(|s| format!("{} · {}", s.slug, s.summary))
            .collect(),
        "recipe" => content::recipes()
            .iter()
            .map(|r| format!("{} · {}", r.slug, r.summary))
            .collect(),
        "rule" => rules().map(|(slug, _)| slug.to_string()).collect(),
        _ => return Err("choose skill, recipe, rule or search".into()),
    };
    Ok(lines
        .into_iter()
        .filter(|s| matches(s))
        .collect::<Vec<_>>()
        .join("\n"))
}
