//! What the theme surfaces show (spec 3868 UI-10, UI-11), read from the
//! server's S-2 and S-3 data: the token set's groups in file order, each
//! theme's resolved values per mode with the formula a derived one came
//! from, and the changes since the page opened. Values are shown as the
//! server resolved them: nothing is derived here.
//!
//! Plain functions, so they are tested natively.

use std::collections::{BTreeMap, BTreeSet};

use serde::Deserialize;
use serde_json::Value as Json;

use crate::logic::{Entry, Problem};

/// The kind the server gives the token set in the themes list.
pub(crate) const TOKEN_SET: &str = "tokens";
/// The kind of a theme file.
pub(crate) const THEME: &str = "theme";
/// A radius this large rounds any box fully.
const FULL_RADIUS: f32 = 999.0;
/// The longest spacing bar and the largest type sample.
const BAR_MAX: f32 = 40.0;
const TYPE_MAX: f32 = 28.0;
/// How many of a tone's colours its row shows.
const TONE_SWATCHES: usize = 3;

/// A token set's group, with its tokens' runtime names in file order.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct TokenGroup {
    pub name: String,
    pub tokens: Vec<String>,
}

/// A theme as S-3 resolves it.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub(crate) struct Resolved {
    pub extends: Option<String>,
    pub default_mode: String,
    pub modes: Vec<ModeValues>,
    /// Each token's kind, by runtime name.
    pub kinds: BTreeMap<String, String>,
    /// The tone groups, by name.
    pub groups: BTreeMap<String, ToneGroup>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub(crate) struct ModeValues {
    pub name: String,
    pub scheme: Option<String>,
    pub values: BTreeMap<String, TokenValue>,
}

/// One value: what it is and, for a derived one, the formula.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub(crate) struct TokenValue {
    pub value: Json,
    pub derive: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub(crate) struct ToneGroup {
    pub members: Vec<String>,
    pub tokens: Vec<String>,
}

impl Resolved {
    /// The theme an entry's `resolved` holds.
    pub(crate) fn of(entry: &Entry) -> Option<Resolved> {
        serde_json::from_value(entry.resolved.clone()?).ok()
    }

    fn with_scheme(&self, scheme: &str) -> Option<&ModeValues> {
        self.modes.iter().find(|m| m.scheme.as_deref() == Some(scheme))
    }

    pub(crate) fn schemes(&self) -> Schemes {
        Schemes { light: self.with_scheme("light").is_some(), dark: self.with_scheme("dark").is_some() }
    }

    pub(crate) fn follows_system(&self) -> bool {
        self.default_mode == "system"
    }

    /// The mode a frame draws for the footer's `choice` (`system`, `light`,
    /// `dark`, `both` or `mode:<name>`): System is the machine's scheme,
    /// Light + dark reads light's.
    pub(crate) fn drawn_mode(&self, choice: &str, os_dark: bool) -> Option<&ModeValues> {
        let by_name = |n: &str| self.modes.iter().find(|m| m.name == n);
        let found = match choice {
            "system" => self.with_scheme(if os_dark { "dark" } else { "light" }),
            "light" | "both" => self.with_scheme("light"),
            "dark" => self.with_scheme("dark"),
            other => other.strip_prefix("mode:").and_then(by_name).or_else(|| by_name(&self.default_mode)),
        };
        found.or_else(|| by_name(&self.default_mode)).or_else(|| self.modes.first())
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Schemes {
    pub light: bool,
    pub dark: bool,
}

impl Schemes {
    pub(crate) fn both(self) -> bool {
        self.light && self.dark
    }
}

/// A value as a row writes it: the hex, the bare number of a length in
/// points, else the number with its unit.
pub(crate) fn format_value(value: &Json) -> String {
    let Some((unit, inner)) = value.as_object().and_then(|o| o.iter().next()) else {
        return value.as_str().map_or_else(|| value.to_string(), str::to_owned);
    };
    let number = inner.as_f64().map(trim_number);
    match (unit.as_str(), inner, number) {
        ("color", Json::String(s), _) => s.clone(),
        ("px" | "number", _, Some(n)) => n,
        ("percent", _, Some(n)) => format!("{n}%"),
        (unit, _, Some(n)) => format!("{n}{unit}"),
        _ => inner.as_str().map_or_else(|| inner.to_string(), str::to_owned),
    }
}

fn trim_number(n: f64) -> String {
    if n.fract() == 0.0 && n.abs() < 1e15 {
        format!("{}", n as i64)
    } else {
        format!("{n}")
    }
}

/// `{"full": true}`, a length that rounds any box fully.
fn is_full(value: &Json) -> bool {
    value.get("full").and_then(Json::as_bool) == Some(true)
}

fn length_px(value: &Json) -> Option<f32> {
    if is_full(value) {
        return Some(FULL_RADIUS);
    }
    value.get("px").or_else(|| value.get("number")).and_then(Json::as_f64).map(|n| n as f32)
}

/// Whether a `#RRGGBBAA` colour lets what is under it show.
pub(crate) fn has_alpha(hex: &str) -> bool {
    hex.len() == 9 && !hex[7..].eq_ignore_ascii_case("ff")
}

/// The picture beside a value (UI-10's kind table).
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Sample {
    None,
    /// Colour swatches, one a mode.
    Color(Vec<String>),
    /// A spacing bar this long.
    Bar(f32),
    /// A box with this corner.
    Corner(f32),
    /// "Aa" at this size.
    Type(f32),
}

fn group_is(group: &str, word: &str) -> bool {
    group.to_ascii_lowercase().contains(word)
}

/// What a value reads as and its sample, by its kind and its group's name.
/// Colours get their swatches from the theme's modes, not from here.
pub(crate) fn sample_and_text(kind: &str, group: &str, value: &Json, full: &str) -> (Sample, String) {
    let text = if is_full(value) { full.to_owned() } else { format_value(value) };
    if kind == "color" {
        return (Sample::None, text);
    }
    let size = length_px(value);
    if kind == "length" && group_is(group, "radius") {
        let shown = match size {
            Some(n) if n >= FULL_RADIUS => full.to_owned(),
            _ => text,
        };
        return (size.map_or(Sample::None, Sample::Corner), shown);
    }
    if kind == "length" && group_is(group, "spac") {
        return (size.map_or(Sample::None, |n| Sample::Bar(n.min(BAR_MAX))), text);
    }
    if kind == "length" && group_is(group, "type") {
        return (size.map_or(Sample::None, |n| Sample::Type(n.min(TYPE_MAX))), text);
    }
    (Sample::None, text)
}

/// Each (theme, mode, token)'s value when the page first saw it.
pub(crate) type Baseline = BTreeMap<(String, String, String), Json>;

/// Remember the values of `theme` not seen before.
pub(crate) fn record(baseline: &mut Baseline, theme: &str, resolved: &Resolved) {
    for mode in &resolved.modes {
        for (token, value) in &mode.values {
            baseline.entry((theme.to_owned(), mode.name.clone(), token.clone())).or_insert_with(|| value.value.clone());
        }
    }
}

/// One mode's colour of a token.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ModeColor {
    pub mode: String,
    pub scheme: Option<String>,
    pub hex: String,
}

/// One token's row or card.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Row {
    pub token: String,
    pub sample: Sample,
    /// The value in the mode drawn.
    pub value: String,
    /// The mode `value` is of.
    pub mode: String,
    /// A colour's value in every mode; empty for other kinds.
    pub colors: Vec<ModeColor>,
    pub formula: Option<String>,
    /// What it read before it changed, while the page was open.
    pub was: Option<String>,
    /// On the token set's page: a theme that gives it no value.
    pub not_set: Option<String>,
}

impl Row {
    /// The colours of the light and dark modes, light first; a theme with
    /// neither scheme shows the mode drawn.
    pub(crate) fn swatches(&self) -> Vec<String> {
        let of = |scheme: &str| self.colors.iter().find(|c| c.scheme.as_deref() == Some(scheme)).map(|c| c.hex.clone());
        let schemed: Vec<String> = [of("light"), of("dark")].into_iter().flatten().collect();
        if schemed.is_empty() {
            self.colors.iter().filter(|c| c.mode == self.mode).map(|c| c.hex.clone()).collect()
        } else {
            schemed
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Group {
    pub name: String,
    /// Whether it is colours (cards on a page).
    pub color: bool,
    /// Whether its swatches are a light and a dark one.
    pub light_dark: bool,
    pub rows: Vec<Row>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Tone {
    pub name: String,
    pub swatches: Vec<String>,
    pub rows: Vec<Row>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ToneSection {
    pub name: String,
    pub tones: Vec<Tone>,
}

/// A theme as the tab and the page draw it.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct ThemeModel {
    pub groups: Vec<Group>,
    pub tones: Vec<ToneSection>,
    /// How many token-set tokens and tone members it has.
    pub tokens: usize,
    pub tone_count: usize,
}

impl ThemeModel {
    /// The groups and tones left once the token filter is applied.
    pub(crate) fn filtered(&self, filter: &str) -> ThemeModel {
        let needle = filter.trim().to_lowercase();
        if needle.is_empty() {
            return self.clone();
        }
        let keep = |rows: &[Row]| rows.iter().filter(|r| r.token.to_lowercase().contains(&needle)).cloned().collect::<Vec<_>>();
        let groups = self
            .groups
            .iter()
            .filter_map(|g| Some(Group { rows: keep(&g.rows), ..g.clone() }).filter(|g| !g.rows.is_empty()))
            .collect();
        let tones = self
            .tones
            .iter()
            .filter_map(|s| {
                let tones: Vec<Tone> = s.tones.iter().filter_map(|t| Some(Tone { rows: keep(&t.rows), ..t.clone() }).filter(|t| !t.rows.is_empty())).collect();
                (!tones.is_empty()).then(|| ToneSection { name: s.name.clone(), tones })
            })
            .collect();
        ThemeModel { groups, tones, ..self.clone() }
    }
}

/// What a model is built from.
pub(crate) struct Build<'a> {
    pub theme: &'a str,
    pub resolved: &'a Resolved,
    /// The token set's groups.
    pub set: &'a [TokenGroup],
    pub baseline: &'a Baseline,
    /// The footer's mode choice, and whether the machine is dark.
    pub choice: &'a str,
    pub os_dark: bool,
    /// What a fully round radius is called.
    pub full: &'a str,
}

impl Build<'_> {
    fn row(&self, token: &str, group: &str, drawn: &ModeValues) -> Option<Row> {
        let kind = self.resolved.kinds.get(token).map(String::as_str).unwrap_or_default();
        let colors: Vec<ModeColor> = if kind == "color" {
            self.resolved
                .modes
                .iter()
                .filter_map(|m| {
                    let hex = format_value(&m.values.get(token)?.value);
                    Some(ModeColor { mode: m.name.clone(), scheme: m.scheme.clone(), hex })
                })
                .collect()
        } else {
            Vec::new()
        };
        // A value the drawn mode lacks shows the first mode that has it.
        let (mode, held) = std::iter::once(drawn)
            .chain(&self.resolved.modes)
            .find_map(|m| Some((m, m.values.get(token)?)))?;
        let (sample, value) = sample_and_text(kind, group, &held.value, self.full);
        let key = (self.theme.to_owned(), mode.name.clone(), token.to_owned());
        let was = self.baseline.get(&key).filter(|was| **was != held.value).map(|was| sample_and_text(kind, group, was, self.full).1);
        let mut row = Row { token: token.to_owned(), sample, value, mode: mode.name.clone(), colors, formula: held.derive.clone(), was, not_set: None };
        if kind == "color" {
            row.sample = Sample::Color(row.swatches());
        }
        Some(row)
    }

    /// The theme's groups, in the token set's order, and its tone groups.
    pub(crate) fn model(&self) -> ThemeModel {
        let Some(drawn) = self.resolved.drawn_mode(self.choice, self.os_dark) else { return ThemeModel::default() };
        let both = self.resolved.schemes().both();
        let groups: Vec<Group> = self
            .set
            .iter()
            .filter_map(|g| {
                let rows: Vec<Row> = g.tokens.iter().filter_map(|t| self.row(t, &g.name, drawn)).collect();
                let color = !rows.is_empty() && rows.iter().all(|r| !r.colors.is_empty());
                (!rows.is_empty()).then(|| Group { name: g.name.clone(), color, light_dark: color && both, rows })
            })
            .collect();
        let tones: Vec<ToneSection> = self
            .resolved
            .groups
            .iter()
            .map(|(name, group)| ToneSection {
                name: name.clone(),
                tones: group
                    .members
                    .iter()
                    .map(|member| {
                        let rows: Vec<Row> =
                            group.tokens.iter().filter_map(|t| self.row(&format!("{name}-{member}-{t}"), name, drawn)).collect();
                        let swatches = rows.iter().filter_map(|r| r.colors.iter().find(|c| c.mode == r.mode)).map(|c| c.hex.clone()).take(TONE_SWATCHES).collect();
                        Tone { name: member.clone(), swatches, rows }
                    })
                    .collect(),
            })
            .collect();
        let tokens = self.set.iter().map(|g| g.tokens.len()).sum();
        let tone_count = tones.iter().map(|s| s.tones.len()).sum();
        ThemeModel { groups, tones, tokens, tone_count }
    }
}

/// On the token set's page: give each token its first theme (the default
/// first) that leaves it without a value in some mode, and add rows for
/// tokens the default theme lacks altogether.
pub(crate) fn mark_not_set(model: &mut ThemeModel, set: &[TokenGroup], themes: &[(String, Resolved)]) {
    let missing = |token: &str| {
        themes.iter().find(|(_, r)| r.modes.iter().any(|m| !m.values.contains_key(token))).map(|(n, _)| n.clone())
    };
    let shown: BTreeSet<String> = model.groups.iter().flat_map(|g| g.rows.iter().map(|r| r.token.clone())).collect();
    for group in set {
        let lacking: Vec<Row> = group
            .tokens
            .iter()
            .filter(|t| !shown.contains(*t))
            .map(|t| Row {
                token: t.clone(),
                sample: Sample::None,
                value: String::new(),
                mode: String::new(),
                colors: Vec::new(),
                formula: None,
                was: None,
                not_set: None,
            })
            .collect();
        if !lacking.is_empty() {
            match model.groups.iter_mut().find(|g| g.name == group.name) {
                Some(g) => g.rows.extend(lacking),
                None => model.groups.push(Group { name: group.name.clone(), color: false, light_dark: false, rows: lacking }),
            }
        }
    }
    for row in model.groups.iter_mut().flat_map(|g| g.rows.iter_mut()) {
        row.not_set = missing(&row.token);
    }
}

/// A theme's values to show: the newest that check clean, else the last
/// that did (`stale`), with the problems that stand in the way. The token
/// set's page also shows values with errors in them when there is no clean
/// save ([`Shown::or_as_it_is`]).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Shown {
    pub resolved: Option<Resolved>,
    pub stale: bool,
    /// The values are an older save's: the newest can't be used.
    pub last_good: bool,
    pub problems: Vec<Problem>,
}

impl Shown {
    /// With no clean save to show, `entry`'s values as they resolve now:
    /// what has a value is right, and what lacks one is what the token
    /// set's page names.
    pub(crate) fn or_as_it_is(mut self, entry: &Entry) -> Shown {
        if self.resolved.is_none() {
            self.resolved = current(entry);
        }
        self
    }
}

/// What `entry` resolves to now, errors or not: `None` for a theme that
/// doesn't load or has no `extends` chain to resolve.
fn current(entry: &Entry) -> Option<Resolved> {
    Resolved::of(entry).filter(|r| !entry.unreadable && !r.modes.is_empty())
}

/// Whether `entry` checks clean, so its values are the current ones.
pub(crate) fn is_good(entry: &Entry) -> bool {
    !entry.unreadable && entry.errors == 0 && entry.resolved.is_some()
}

pub(crate) fn shown(entry: &Entry, good: &BTreeMap<String, Resolved>) -> Shown {
    if is_good(entry) {
        Shown { resolved: Resolved::of(entry), stale: false, last_good: false, problems: Vec::new() }
    } else {
        let resolved = good.get(&entry.path).cloned();
        Shown { last_good: resolved.is_some(), resolved, stale: true, problems: entry.problems.clone() }
    }
}

/// The text a value's press copies (UI-14).
pub(crate) fn token_reference(path: &str, token: &str, value: &str, mode: &str) -> String {
    format!("{path} › {token} = {value} ({mode})")
}

/// The token set's groups, from the themes list.
pub(crate) fn token_set(themes: &[Entry]) -> Option<&Entry> {
    themes.iter().find(|e| e.kind == TOKEN_SET)
}

/// The theme named `name`.
pub(crate) fn theme_named<'a>(themes: &'a [Entry], name: &str) -> Option<&'a Entry> {
    themes.iter().filter(|e| e.kind == THEME).find(|e| e.name.as_deref() == Some(name))
}

/// The project's default theme, else the first.
pub(crate) fn default_theme(themes: &[Entry]) -> Option<&Entry> {
    themes.iter().find(|e| e.kind == THEME && e.default).or_else(|| themes.iter().find(|e| e.kind == THEME))
}

/// Every theme with values, the default first: as each resolves now, so a
/// theme that lacks a value (which makes it an error) still says so, else
/// its last good save.
pub(crate) fn all_themes(themes: &[Entry], good: &BTreeMap<String, Resolved>) -> Vec<(String, Resolved)> {
    let mut entries: Vec<&Entry> = themes.iter().filter(|e| e.kind == THEME).collect();
    entries.sort_by_key(|e| !e.default);
    entries.iter().filter_map(|e| Some((e.name.clone()?, current(e).or_else(|| good.get(&e.path).cloned())?))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn resolved(light: Json, dark: Json) -> Resolved {
        serde_json::from_value(json!({
            "default_mode": "system",
            "kinds": {"color-surface":"color","color-muted":"color","space-md":"length","radius-md":"length","radius-pill":"length",
                "type-body":"length","type-line":"number","motion-fast":"number","intent-info-bg":"color","intent-info-fg":"color",
                "intent-info-pad":"length","intent-info-line":"color"},
            "groups": {"intent": {"members":["info"], "tokens":["bg","fg","line","pad"]}},
            "modes": [{"name":"day","scheme":"light","values":light},{"name":"night","scheme":"dark","values":dark}],
        }))
        .unwrap()
    }

    fn v(value: Json) -> Json {
        json!({"value": value})
    }

    fn set() -> Vec<TokenGroup> {
        let group = |name: &str, tokens: &[&str]| TokenGroup { name: name.into(), tokens: tokens.iter().map(|t| t.to_string()).collect() };
        vec![
            group("space", &["space-md"]),
            group("radius", &["radius-md", "radius-pill"]),
            group("type", &["type-body", "type-line"]),
            group("color", &["color-surface", "color-muted"]),
            group("motion", &["motion-fast"]),
        ]
    }

    fn values(surface: &str) -> Json {
        json!({
            "space-md": v(json!({"px": 120})), "radius-md": v(json!({"px": 8})), "radius-pill": v(json!({"px": 9999})),
            "type-body": v(json!({"px": 40})), "type-line": v(json!({"number": 1.45})), "color-surface": v(json!({"color": surface})),
            "color-muted": {"value": {"color": "#00000080"}, "derive": "mix(color-text, color-surface, 85%)"},
            "motion-fast": v(json!({"number": 150})),
            "intent-info-bg": v(json!({"color": "#111111"})), "intent-info-fg": v(json!({"color": "#222222"})),
            "intent-info-line": v(json!({"color": "#333333"})), "intent-info-pad": v(json!({"px": 4})),
        })
    }

    fn model(resolved: &Resolved, baseline: &Baseline, choice: &str) -> ThemeModel {
        Build { theme: "brand", resolved, set: &set(), baseline, choice, os_dark: false, full: "full" }.model()
    }

    fn row<'a>(m: &'a ThemeModel, token: &str) -> &'a Row {
        m.groups.iter().flat_map(|g| &g.rows).find(|r| r.token == token).unwrap()
    }

    /// UI-10's kind table, a row each, with groups in the token set's order.
    #[test]
    fn a_sample_and_a_value_for_each_kind_of_row() {
        let r = resolved(values("#FFFFFF"), values("#101010"));
        let m = model(&r, &Baseline::new(), "system");
        assert_eq!(m.groups.iter().map(|g| g.name.as_str()).collect::<Vec<_>>(), ["space", "radius", "type", "color", "motion"]);
        let of = |token: &str| (row(&m, token).sample.clone(), row(&m, token).value.clone());
        assert_eq!(of("color-surface"), (Sample::Color(vec!["#FFFFFF".into(), "#101010".into()]), "#FFFFFF".into()));
        assert_eq!(of("space-md"), (Sample::Bar(40.0), "120".into()), "a bar 40 long at most");
        assert_eq!(of("radius-md"), (Sample::Corner(8.0), "8".into()));
        assert_eq!(of("radius-pill"), (Sample::Corner(9999.0), "full".into()));
        assert_eq!(of("type-body"), (Sample::Type(28.0), "40".into()), "Aa 28 at most");
        assert_eq!(of("type-line"), (Sample::None, "1.45".into()), "a number has no sample");
        assert_eq!(of("motion-fast"), (Sample::None, "150".into()), "anything else as written");
        assert!(m.groups[3].light_dark && !m.groups[0].light_dark);
        assert_eq!(row(&m, "color-muted").formula.as_deref(), Some("mix(color-text, color-surface, 85%)"));
        assert!(has_alpha("#00000080") && !has_alpha("#000000FF") && !has_alpha("#000000"));
    }

    #[test]
    fn a_colour_reads_the_mode_drawn_and_light_in_light_plus_dark() {
        let r = resolved(values("#FFFFFF"), values("#101010"));
        for (choice, hex, mode) in [("system", "#FFFFFF", "day"), ("light", "#FFFFFF", "day"), ("dark", "#101010", "night"), ("both", "#FFFFFF", "day")] {
            let m = model(&r, &Baseline::new(), choice);
            let row = row(&m, "color-surface");
            assert_eq!((row.value.as_str(), row.mode.as_str()), (hex, mode), "{choice}");
        }
        let os_dark = Build { theme: "brand", resolved: &r, set: &set(), baseline: &Baseline::new(), choice: "system", os_dark: true, full: "full" }.model();
        assert_eq!(row(&os_dark, "color-surface").value, "#101010");
    }

    #[test]
    fn a_value_changed_while_the_page_was_open_says_what_it_was() {
        let before = resolved(values("#3355FF"), values("#101010"));
        let mut baseline = Baseline::new();
        record(&mut baseline, "brand", &before);
        assert_eq!(row(&model(&before, &baseline, "light"), "color-surface").was, None);
        let after = resolved(values("#FF0000"), values("#101010"));
        record(&mut baseline, "brand", &after);
        let m = model(&after, &baseline, "light");
        assert_eq!(row(&m, "color-surface").was.as_deref(), Some("#3355FF"), "the first value stays the one compared with");
        assert_eq!(row(&m, "space-md").was, None);
    }

    #[test]
    fn tone_groups_hold_a_row_a_tone_with_three_swatches() {
        let m = model(&resolved(values("#FFFFFF"), values("#101010")), &Baseline::new(), "light");
        assert_eq!(m.tones.len(), 1);
        let info = &m.tones[0].tones[0];
        assert_eq!((m.tones[0].name.as_str(), info.name.as_str()), ("intent", "info"));
        assert_eq!(info.swatches, ["#111111", "#222222", "#333333"]);
        assert_eq!(info.rows.len(), 4);
        assert_eq!((m.tokens, m.tone_count), (8, 1));
        let found = m.filtered("color-s");
        assert_eq!(found.groups.len(), 1);
        assert!(found.tones.is_empty());
    }

    #[test]
    fn the_token_set_page_names_a_theme_without_a_value() {
        let full = resolved(values("#FFFFFF"), values("#101010"));
        let mut lacking = values("#101010");
        lacking.as_object_mut().unwrap().remove("space-md");
        let other = resolved(values("#FFFFFF"), lacking);
        let mut default_lacks = values("#FFFFFF");
        default_lacks.as_object_mut().unwrap().remove("motion-fast");
        let default = resolved(default_lacks.clone(), default_lacks);
        let mut m = model(&default, &Baseline::new(), "light");
        mark_not_set(&mut m, &set(), &[("brand".into(), default.clone()), ("night".into(), other), ("x".into(), full)]);
        assert_eq!(row(&m, "space-md").not_set.as_deref(), Some("night"));
        assert_eq!(row(&m, "motion-fast").not_set.as_deref(), Some("brand"), "a row even with no value at all");
        assert_eq!(row(&m, "type-body").not_set, None);
    }

    #[test]
    fn a_theme_with_errors_shows_the_last_good_values() {
        let good = resolved(values("#FFFFFF"), values("#101010"));
        let mut entry = Entry { path: "design/themes/brand.theme.json".into(), kind: THEME.into(), errors: 1, ..Entry::default() };
        let held = BTreeMap::from([(entry.path.clone(), good.clone())]);
        assert_eq!(shown(&entry, &held).resolved, Some(good));
        assert!(shown(&entry, &held).stale);
        assert_eq!(shown(&entry, &BTreeMap::new()).resolved, None, "never drawn");
        entry.errors = 0;
        entry.resolved = Some(json!({"default_mode": "light"}));
        assert!(!shown(&entry, &held).stale);
    }

    #[test]
    fn a_token_reference_names_the_file_token_value_and_mode() {
        assert_eq!(
            token_reference("design/themes/brand.theme.json", "color-primary", "#0E7490", "light"),
            "design/themes/brand.theme.json › color-primary = #0E7490 (light)"
        );
    }
}
