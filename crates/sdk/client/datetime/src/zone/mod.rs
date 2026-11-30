//! Named time zones: the UTC offset of any IANA zone at any instant, from
//! the platform's own zone database (nothing is bundled).
//!
//! | Platform | Source |
//! | --- | --- |
//! | web | `Intl.DateTimeFormat` with `timeZone`, through web-glue |
//! | iOS, macOS | CoreFoundation `CFTimeZone` |
//! | Android | the system `tzdata` file (what bionic reads), parsed as TZif |
//! | Linux, other unix | TZif files in `$TZDIR` or `/usr/share/zoneinfo` |
//! | Windows | ICU in `icu.dll` (Windows 10 1903 and later) |
//!
//! Names are checked the same way everywhere before the platform sees
//! them (letters, digits, `/ _ - +`; no `..`, no leading `/`), and `UTC`
//! needs no data at all. Beyond that a zone is whatever the platform's
//! database knows: canonical IANA names (`America/Toronto`) work on every
//! platform; old aliases (`US/Eastern`) and case variants depend on it.
//!
//! Zones are pure data, so they don't go through the [`Clock`]: a faked
//! clock changes "now" and the local zone, not what `Europe/Paris` is.
//! Each name is looked up once per process; a zone database the system
//! updates while the app runs is seen after a restart.
//!
//! [`Clock`]: crate::Clock

use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, RwLock};

use crate::{Timestamp, UtcOffset};

#[cfg(target_vendor = "apple")]
mod apple;
// Apple's runtime uses CoreFoundation; the file readers still build there
// for their tests (which read the system's zone files).
#[cfg(any(
    all(
        not(target_arch = "wasm32"),
        not(windows),
        not(target_vendor = "apple")
    ),
    all(test, unix)
))]
#[cfg_attr(target_vendor = "apple", allow(dead_code))]
mod files;
#[cfg(any(
    all(
        not(target_arch = "wasm32"),
        not(windows),
        not(target_vendor = "apple")
    ),
    all(test, unix)
))]
#[cfg_attr(target_vendor = "apple", allow(dead_code))]
mod tzif;
#[cfg(windows)]
mod windows;

/// Where a zone's offsets come from.
#[derive(Debug)]
enum Rules {
    /// `UTC` and its spellings: no data needed.
    Utc,
    #[cfg(target_vendor = "apple")]
    Cf(apple::CfZone),
    #[cfg(all(
        not(target_arch = "wasm32"),
        not(windows),
        not(target_vendor = "apple")
    ))]
    Tzif(tzif::Tzif),
    #[cfg(windows)]
    Icu(windows::IcuZone),
    /// The browser's `Intl`, by name.
    #[cfg(target_arch = "wasm32")]
    Intl,
}

/// An IANA time zone (`"Europe/Paris"`), with its offsets at every
/// instant: past rules, today's, and the current rule carried forward.
///
/// Cheap to clone (shared). [`Zone::named`] is the way in.
#[derive(Clone)]
pub struct Zone {
    inner: Arc<Inner>,
}

struct Inner {
    name: String,
    rules: Rules,
}

impl fmt::Debug for Zone {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Zone").field(&self.inner.name).finish()
    }
}

impl PartialEq for Zone {
    fn eq(&self, other: &Zone) -> bool {
        self.inner.name == other.inner.name
    }
}

impl Eq for Zone {}

/// Names looked up so far (`None`: unknown), so a zone is read and parsed
/// once per process however often it is asked for.
static ZONES: RwLock<Option<HashMap<String, Option<Zone>>>> = RwLock::new(None);
/// Past this many names, lookups stop being remembered: a caller feeding
/// arbitrary strings can't grow the cache without bound.
const MAX_REMEMBERED: usize = 512;

/// Whether `name` is shaped like an IANA zone name. The same check on
/// every platform, so a name is refused alike everywhere (and never
/// reaches a file path as `..` or an absolute path).
fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && !name.starts_with('/')
        && !name.ends_with('/')
        && !name.contains("//")
        && !name.split('/').any(|part| part == "." || part == "..")
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'_' | b'-' | b'+'))
}

fn load(name: &str) -> Option<Rules> {
    if matches!(
        name,
        "UTC" | "Etc/UTC" | "Etc/UCT" | "UCT" | "Etc/Zulu" | "Zulu" | "Universal" | "Etc/Universal"
    ) {
        return Some(Rules::Utc);
    }
    #[cfg(target_vendor = "apple")]
    return apple::load(name).map(Rules::Cf);
    #[cfg(all(
        not(target_arch = "wasm32"),
        not(windows),
        not(target_vendor = "apple")
    ))]
    return files::load(name).map(Rules::Tzif);
    #[cfg(windows)]
    return windows::load(name).map(Rules::Icu);
    #[cfg(target_arch = "wasm32")]
    return crate::platform::zone_open(name).then_some(Rules::Intl);
}

impl Zone {
    /// The zone called `name` (`"America/Toronto"`), or `None` when the
    /// platform's zone database doesn't know it.
    pub fn named(name: &str) -> Option<Zone> {
        if !valid_name(name) {
            return None;
        }
        if let Some(found) = ZONES
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .and_then(|m| m.get(name))
        {
            return found.clone();
        }
        let zone = load(name).map(|rules| Zone {
            inner: Arc::new(Inner {
                name: name.to_owned(),
                rules,
            }),
        });
        let mut cache = ZONES.write().unwrap_or_else(|e| e.into_inner());
        let cache = cache.get_or_insert_with(HashMap::new);
        if cache.len() < MAX_REMEMBERED {
            cache.insert(name.to_owned(), zone.clone());
        }
        zone
    }

    /// Its name, as it was asked for.
    pub fn name(&self) -> &str {
        &self.inner.name
    }

    /// Its UTC offset at `at`, under the rule in force then.
    pub fn offset_at(&self, at: Timestamp) -> UtcOffset {
        let t = at.unix_seconds();
        let seconds = match &self.inner.rules {
            Rules::Utc => 0,
            #[cfg(target_vendor = "apple")]
            Rules::Cf(z) => z.offset_at(t),
            #[cfg(all(
                not(target_arch = "wasm32"),
                not(windows),
                not(target_vendor = "apple")
            ))]
            Rules::Tzif(z) => z.offset_at(t),
            #[cfg(windows)]
            Rules::Icu(z) => z.offset_at(t),
            #[cfg(target_arch = "wasm32")]
            Rules::Intl => crate::platform::zone_offset_seconds(&self.inner.name, t),
        };
        UtcOffset::from_platform_seconds(seconds)
    }
}

/// Zone `name`'s UTC offset at `at`: [`Zone::named`] then
/// [`Zone::offset_at`]. `None` when the zone is unknown.
pub fn zone_offset_at(name: &str, at: Timestamp) -> Option<UtcOffset> {
    Zone::named(name).map(|z| z.offset_at(at))
}

#[cfg(test)]
mod tests {
    use super::valid_name;

    #[test]
    fn names_are_checked_alike_everywhere() {
        for ok in [
            "America/Toronto",
            "UTC",
            "Etc/GMT+5",
            "America/Port-au-Prince",
            "America/Argentina/Buenos_Aires",
            "EST5EDT",
        ] {
            assert!(valid_name(ok), "{ok}");
        }
        for bad in [
            "",
            "/etc/passwd",
            "../../etc/passwd",
            "America/../../x",
            "America//Toronto",
            "America/",
            "+05:00",
            "Europe/Paris\0",
            "Asia/Tōkyō",
            "./UTC",
        ] {
            assert!(!valid_name(bad), "{bad:?}");
        }
        assert!(!valid_name(&"A".repeat(65)));
    }
}

/// On Apple, the TZif reader (Linux's and Android's) against
/// CoreFoundation (Apple's), for every zone the system has: the two
/// platforms' answers must be the same.
#[cfg(all(test, target_vendor = "apple"))]
mod agree {
    fn names(dir: &std::path::Path, prefix: &str, out: &mut Vec<String>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let full = if prefix.is_empty() {
                name.clone()
            } else {
                format!("{prefix}/{name}")
            };
            let path = e.path();
            if path.is_dir() {
                if !matches!(name.as_str(), "posix" | "right") {
                    names(&path, &full, out);
                }
            } else if name.chars().next().is_some_and(|c| c.is_ascii_uppercase())
                && !name.contains('.')
            {
                out.push(full);
            }
        }
    }

    #[test]
    fn tzif_files_and_core_foundation_agree_for_every_zone() {
        let root = std::path::Path::new("/usr/share/zoneinfo");
        let mut all = Vec::new();
        names(root, "", &mut all);
        let mut checked = 0;
        for name in &all {
            let (Some(cf), Some(file)) = (
                super::apple::load(name),
                std::fs::read(root.join(name))
                    .ok()
                    .and_then(|b| super::tzif::Tzif::parse(&b)),
            ) else {
                continue;
            };
            // Every 9 days and 7 hours from 1900 to 2100: every season,
            // through every rule change and well past the files' ends.
            let mut t: i64 = -2_208_988_800;
            while t < 4_102_444_800 {
                assert_eq!(file.offset_at(t), cf.offset_at(t), "{name} at {t}");
                t += 9 * 86_400 + 7 * 3600;
            }
            checked += 1;
        }
        assert!(checked > 300, "only {checked} zones");
    }
}
