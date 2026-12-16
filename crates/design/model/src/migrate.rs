//! Format migrations, run on load. One function per step (`1 → 2`); the
//! untargeted files stay at format 1 until an explicit kit edit.

use serde_json::Value as Json;

use crate::model::FORMAT;

/// Migrates one file from a format to the next.
type Step = fn(Json) -> Result<Json, String>;

/// Each step: `(from, step)`.
const STEPS: &[(u32, Step)] = &[(1, Ok)];

/// Bring a raw model file up to [`FORMAT`].
pub fn migrate(mut raw: Json) -> Result<Json, String> {
    let mut format = raw
        .get("format")
        .and_then(Json::as_u64)
        .and_then(|n| u32::try_from(n).ok())
        .ok_or("expected a numeric format")?;
    if format == 1 && raw["kit"].is_null() {
        return Ok(raw);
    }
    if format > FORMAT {
        return Err(format!(
            "format {format} is newer than this server ({FORMAT}); update design-mcp"
        ));
    }
    while format < FORMAT {
        let step = STEPS
            .iter()
            .find(|(from, _)| *from == format)
            .ok_or_else(|| format!("no migration from format {format}"))?;
        raw = (step.1)(raw)?;
        format += 1;
        raw["format"] = Json::from(format);
    }
    Ok(raw)
}
