//! Zone data from the system's files: Linux (and other unix) reads one
//! TZif file per zone from `$TZDIR` or `/usr/share/zoneinfo`; Android
//! keeps every zone in one `tzdata` file, which bionic itself reads for
//! the local zone, so the answer is the platform's own (and its updates,
//! which Android ships through the tzdata APEX).

use super::tzif::Tzif;

/// The zone `name` (already checked by `valid_name`) from the system's
/// files.
#[cfg(not(target_os = "android"))]
pub(crate) fn load(name: &str) -> Option<Tzif> {
    let dirs = std::env::var_os("TZDIR")
        .map(std::path::PathBuf::from)
        .into_iter()
        .chain(
            [
                "/usr/share/zoneinfo",
                "/usr/lib/zoneinfo",
                "/usr/share/lib/zoneinfo",
            ]
            .map(Into::into),
        );
    dirs.into_iter()
        .find_map(|dir| std::fs::read(dir.join(name)).ok())
        .and_then(|b| Tzif::parse(&b))
}

/// The zone `name` from Android's `tzdata`: the APEX's (Android 10 and
/// later, updated apart from the OS), else the system image's.
#[cfg(target_os = "android")]
pub(crate) fn load(name: &str) -> Option<Tzif> {
    let root = std::env::var("ANDROID_ROOT").unwrap_or_else(|_| "/system".into());
    let paths = [
        "/apex/com.android.tzdata/etc/tz/tzdata".to_string(),
        format!("{root}/usr/share/zoneinfo/tzdata"),
    ];
    let file = paths.iter().find_map(|p| std::fs::read(p).ok())?;
    android_entry(&file, name).and_then(Tzif::parse)
}

/// Zone `name`'s TZif bytes inside an Android `tzdata` file: a 24-byte
/// header (`tzdata2024a\0`, then big-endian offsets of the index, the data
/// and the final section), an index of 52-byte entries (a 40-byte
/// NUL-padded name, the zone's start within the data, its length, and an
/// unused field), then the zones' TZif files back to back.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub(crate) fn android_entry<'a>(file: &'a [u8], name: &str) -> Option<&'a [u8]> {
    const ENTRY: usize = 52;
    const NAME: usize = 40;
    if !file.starts_with(b"tzdata") {
        return None;
    }
    let be = |at: usize| -> Option<usize> {
        Some(u32::from_be_bytes(file.get(at..at + 4)?.try_into().ok()?) as usize)
    };
    let (index, data) = (be(12)?, be(16)?);
    let entries = file.get(index..data)?;
    entries.chunks_exact(ENTRY).find_map(|e| {
        let raw = &e[..NAME];
        let len = raw.iter().position(|&b| b == 0).unwrap_or(NAME);
        if &raw[..len] != name.as_bytes() {
            return None;
        }
        let word = |at: usize| u32::from_be_bytes(e[at..at + 4].try_into().unwrap()) as usize;
        let start = data.checked_add(word(NAME))?;
        file.get(start..start.checked_add(word(NAME + 4))?)
    })
}

#[cfg(test)]
mod tests {
    use super::android_entry;

    /// A `tzdata` file holding `zones`, built as Android's `ZoneCompactor`
    /// writes one.
    fn tzdata(zones: &[(&str, &[u8])]) -> Vec<u8> {
        let index = 24usize;
        let data = index + 52 * zones.len();
        let mut out = b"tzdata2026a\0".to_vec();
        out.extend((index as u32).to_be_bytes());
        out.extend((data as u32).to_be_bytes());
        out.extend(0u32.to_be_bytes());
        let mut start = 0u32;
        for (name, bytes) in zones {
            let mut n = name.as_bytes().to_vec();
            n.resize(40, 0);
            out.extend(n);
            out.extend(start.to_be_bytes());
            out.extend((bytes.len() as u32).to_be_bytes());
            out.extend(0u32.to_be_bytes());
            start += bytes.len() as u32;
        }
        for (_, bytes) in zones {
            out.extend(*bytes);
        }
        out
    }

    #[test]
    fn android_tzdata_entries_are_found_by_exact_name() {
        let file = tzdata(&[
            ("America/Toronto", b"TORONTO"),
            ("Asia/Kolkata", b"KOLKATA!"),
            ("UTC", b"U"),
        ]);
        assert_eq!(android_entry(&file, "Asia/Kolkata"), Some(&b"KOLKATA!"[..]));
        assert_eq!(
            android_entry(&file, "America/Toronto"),
            Some(&b"TORONTO"[..])
        );
        assert_eq!(android_entry(&file, "UTC"), Some(&b"U"[..]));
        assert_eq!(
            android_entry(&file, "America/Toront"),
            None,
            "a prefix is not a match"
        );
        assert_eq!(android_entry(&file, "Europe/Paris"), None);
        assert_eq!(android_entry(b"not tzdata", "UTC"), None);
        // A truncated file: the entry points past the end.
        assert_eq!(android_entry(&file[..file.len() - 3], "UTC"), None);
    }
}
