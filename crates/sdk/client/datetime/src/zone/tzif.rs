//! TZif (RFC 8536): the compiled zone files of the IANA database, as
//! Linux ships them in `/usr/share/zoneinfo` and Android inside its
//! `tzdata` file. Read here rather than through libc, whose `localtime_r`
//! only answers for the process' own zone.
//!
//! A file lists transitions (instants where the offset changes) and the
//! offsets between them; past its last transition, its footer's POSIX TZ
//! rule (`EST5EDT,M3.2.0,M11.1.0`) gives the offset. Modern "slim" files
//! stop their transitions at the present rule's start and rely on the
//! footer for every later year, so the rule is implemented in full.

/// A parsed zone file: offsets (seconds east of UTC) at any instant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Tzif {
    /// Transition instants (Unix seconds), ascending.
    transitions: Vec<i64>,
    /// For each transition, the offset in force from it on.
    offsets_after: Vec<i32>,
    /// The offset before the first transition (time type 0).
    initial: i32,
    /// The footer rule, for instants past the last transition.
    rule: Option<Rule>,
}

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let end = self.at.checked_add(n)?;
        let out = self.bytes.get(self.at..end)?;
        self.at = end;
        Some(out)
    }

    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_be_bytes(self.take(4)?.try_into().ok()?))
    }
}

/// One TZif header's counts.
struct Counts {
    isut: usize,
    isstd: usize,
    leap: usize,
    time: usize,
    types: usize,
    chars: usize,
}

fn header(r: &mut Reader<'_>) -> Option<(u8, Counts)> {
    if r.take(4)? != b"TZif" {
        return None;
    }
    let version = r.take(1)?[0];
    r.take(15)?;
    let mut n = [0usize; 6];
    for slot in &mut n {
        *slot = r.u32()? as usize;
    }
    let [isut, isstd, leap, time, types, chars] = n;
    Some((
        version,
        Counts {
            isut,
            isstd,
            leap,
            time,
            types,
            chars,
        },
    ))
}

impl Tzif {
    /// Parse a TZif file (version 1, or the 64-bit block and footer of
    /// version 2 and later). `None` for anything malformed.
    pub(crate) fn parse(bytes: &[u8]) -> Option<Tzif> {
        let mut r = Reader { bytes, at: 0 };
        let (version, v1) = header(&mut r)?;
        let (time_size, counts) = if version >= b'2' {
            // Skip the 32-bit block: the 64-bit one follows it.
            let v1_len = v1.time * 5 + v1.types * 6 + v1.chars + v1.leap * 8 + v1.isstd + v1.isut;
            r.take(v1_len)?;
            let (_, v2) = header(&mut r)?;
            (8, v2)
        } else {
            (4, v1)
        };
        if counts.types == 0 {
            return None;
        }
        let mut transitions = Vec::with_capacity(counts.time);
        for _ in 0..counts.time {
            let b = r.take(time_size)?;
            transitions.push(if time_size == 8 {
                i64::from_be_bytes(b.try_into().ok()?)
            } else {
                i64::from(i32::from_be_bytes(b.try_into().ok()?))
            });
        }
        let indices = r.take(counts.time)?.to_vec();
        let mut types = Vec::with_capacity(counts.types);
        for _ in 0..counts.types {
            let b = r.take(6)?;
            types.push(i32::from_be_bytes(b[..4].try_into().ok()?));
        }
        let offsets_after = indices
            .iter()
            .map(|&i| types.get(usize::from(i)).copied())
            .collect::<Option<Vec<_>>>()?;
        r.take(counts.chars + counts.leap * (time_size + 4) + counts.isstd + counts.isut)?;
        let rule = if version >= b'2' {
            // "\n<rule>\n"; an empty rule means none.
            let rest = &bytes[r.at..];
            let text = rest.strip_prefix(b"\n")?;
            let end = text.iter().position(|&b| b == b'\n')?;
            let text = std::str::from_utf8(&text[..end]).ok()?;
            if text.is_empty() {
                None
            } else {
                Some(Rule::parse(text)?)
            }
        } else {
            None
        };
        Some(Tzif {
            transitions,
            offsets_after,
            initial: types[0],
            rule,
        })
    }

    /// Seconds east of UTC at Unix second `t`.
    pub(crate) fn offset_at(&self, t: i64) -> i32 {
        match self.transitions.partition_point(|&x| x <= t) {
            0 => match (&self.rule, self.transitions.is_empty()) {
                // A file with no transitions at all is its rule.
                (Some(rule), true) => rule.offset_at(t),
                _ => self.initial,
            },
            n if n == self.transitions.len() => match &self.rule {
                Some(rule) => rule.offset_at(t),
                None => self.offsets_after[n - 1],
            },
            n => self.offsets_after[n - 1],
        }
    }
}

/// A POSIX TZ rule: a standard offset, and optionally a daylight one with
/// the dates it starts and ends each year.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Rule {
    /// Seconds east of UTC.
    std: i32,
    dst: Option<Dst>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Dst {
    offset: i32,
    start: (Date, i32),
    end: (Date, i32),
}

/// When in a year a change happens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Date {
    /// `Jn`: day 1 to 365, February 29 never counted.
    Julian(u16),
    /// `n`: day 0 to 365, February 29 counted.
    Zero(u16),
    /// `Mm.w.d`: weekday `d` (0 Sunday) of week `w` (5: the last) of
    /// month `m`.
    Month(u8, u8, u8),
}

struct Text<'a>(&'a [u8]);

impl Text<'_> {
    fn peek(&self) -> Option<u8> {
        self.0.first().copied()
    }

    fn eat(&mut self, b: u8) -> bool {
        if self.peek() == Some(b) {
            self.0 = &self.0[1..];
            true
        } else {
            false
        }
    }

    fn number(&mut self) -> Option<i64> {
        let digits = self.0.iter().take_while(|b| b.is_ascii_digit()).count();
        if digits == 0 {
            return None;
        }
        let n = std::str::from_utf8(&self.0[..digits]).ok()?.parse().ok()?;
        self.0 = &self.0[digits..];
        Some(n)
    }

    /// A zone abbreviation: `EST`, or `<-03>` quoted.
    fn name(&mut self) -> Option<()> {
        if self.eat(b'<') {
            let end = self.0.iter().position(|&b| b == b'>')?;
            self.0 = &self.0[end + 1..];
            return Some(());
        }
        let n = self
            .0
            .iter()
            .take_while(|b| b.is_ascii_alphabetic())
            .count();
        (n >= 3).then(|| self.0 = &self.0[n..])
    }

    /// `[+-]hh[:mm[:ss]]` in seconds; hours up to 167 (RFC 8536).
    fn time(&mut self) -> Option<i32> {
        let sign = if self.eat(b'-') {
            -1
        } else {
            self.eat(b'+');
            1
        };
        let mut secs = self.number().filter(|h| *h <= 167)? * 3600;
        if self.eat(b':') {
            secs += self.number().filter(|m| *m < 60)? * 60;
            if self.eat(b':') {
                secs += self.number().filter(|s| *s < 60)?;
            }
        }
        Some(sign * secs as i32)
    }

    fn date(&mut self) -> Option<Date> {
        let date = if self.eat(b'J') {
            Date::Julian(self.number().filter(|n| (1..=365).contains(n))? as u16)
        } else if self.eat(b'M') {
            let m = self.number().filter(|n| (1..=12).contains(n))? as u8;
            self.eat(b'.').then_some(())?;
            let w = self.number().filter(|n| (1..=5).contains(n))? as u8;
            self.eat(b'.').then_some(())?;
            let d = self.number().filter(|n| *n <= 6)? as u8;
            Date::Month(m, w, d)
        } else {
            Date::Zero(self.number().filter(|n| *n <= 365)? as u16)
        };
        Some(date)
    }

    fn change(&mut self) -> Option<(Date, i32)> {
        let date = self.date()?;
        let time = if self.eat(b'/') {
            self.time()?
        } else {
            2 * 3600
        };
        Some((date, time))
    }
}

/// Days from 1970-01-01 to `y-m-d` (proleptic Gregorian).
fn days_from_civil(y: i64, m: u8, d: u8) -> i64 {
    let (m, d) = (i64::from(m), i64::from(d));
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The year (proleptic Gregorian) of the day `days` from 1970-01-01.
fn year_of(days: i64) -> i64 {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    yoe + era * 400 + i64::from(mp >= 10)
}

fn leap(y: i64) -> bool {
    (y % 4 == 0 && y % 100 != 0) || y % 400 == 0
}

fn month_len(y: i64, m: u8) -> u8 {
    match m {
        2 if leap(y) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

impl Date {
    /// The day (from 1970-01-01) it falls on in year `y`.
    fn day_in(self, y: i64) -> i64 {
        let jan1 = days_from_civil(y, 1, 1);
        match self {
            Date::Julian(n) => {
                let n = i64::from(n);
                jan1 + n - 1 + i64::from(leap(y) && n >= 60)
            }
            Date::Zero(n) => jan1 + i64::from(n),
            Date::Month(m, w, d) => {
                let first = days_from_civil(y, m, 1);
                // 1970-01-01 was a Thursday (4).
                let wd_first = (first + 4).rem_euclid(7);
                let mut day =
                    first + (i64::from(d) - wd_first).rem_euclid(7) + 7 * (i64::from(w) - 1);
                let last = first + i64::from(month_len(y, m)) - 1;
                while day > last {
                    day -= 7;
                }
                day
            }
        }
    }
}

impl Rule {
    pub(crate) fn parse(s: &str) -> Option<Rule> {
        let mut t = Text(s.as_bytes());
        t.name()?;
        // POSIX offsets are west of UTC: negate.
        let std = -t.time()?;
        if t.peek().is_none() {
            return Some(Rule { std, dst: None });
        }
        t.name()?;
        let offset = match t.peek() {
            Some(b',') | None => std + 3600,
            _ => -t.time()?,
        };
        // Without dates, POSIX's default: the US rules.
        let (start, end) = if t.eat(b',') {
            let start = t.change()?;
            t.eat(b',').then_some(())?;
            (start, t.change()?)
        } else {
            ((Date::Month(3, 2, 0), 7200), (Date::Month(11, 1, 0), 7200))
        };
        if t.peek().is_some() {
            return None;
        }
        Some(Rule {
            std,
            dst: Some(Dst { offset, start, end }),
        })
    }

    /// Seconds east of UTC at Unix second `t`.
    pub(crate) fn offset_at(&self, t: i64) -> i32 {
        let Some(dst) = &self.dst else {
            return self.std;
        };
        let year = year_of((t + i64::from(self.std)).div_euclid(86_400));
        // Changes are given in local time: the start in standard time, the
        // end in daylight time.
        let start =
            dst.start.0.day_in(year) * 86_400 + i64::from(dst.start.1) - i64::from(self.std);
        let end = dst.end.0.day_in(year) * 86_400 + i64::from(dst.end.1) - i64::from(dst.offset);
        let in_dst = if start <= end {
            t >= start && t < end
        } else {
            !(t >= end && t < start)
        };
        if in_dst {
            dst.offset
        } else {
            self.std
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(s: &str) -> i64 {
        // "YYYY-MM-DD HH:MM:SS" in UTC.
        let n = |a: usize, b: usize| s[a..b].parse::<i64>().unwrap();
        days_from_civil(n(0, 4), n(5, 7) as u8, n(8, 10) as u8) * 86_400
            + n(11, 13) * 3600
            + n(14, 16) * 60
            + n(17, 19)
    }

    #[test]
    fn civil_days_round_trip() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(days_from_civil(2000, 3, 1), 11_017);
        for d in [-800_000, -1, 0, 59, 60, 10_957, 20_000, 2_000_000] {
            let y = year_of(d);
            assert!(
                days_from_civil(y, 1, 1) <= d && d < days_from_civil(y + 1, 1, 1),
                "{d}"
            );
        }
    }

    #[test]
    fn posix_rules_north_south_and_odd() {
        let toronto = Rule::parse("EST5EDT,M3.2.0,M11.1.0").unwrap();
        assert_eq!(toronto.offset_at(at("2026-03-08 06:59:59")), -5 * 3600);
        assert_eq!(toronto.offset_at(at("2026-03-08 07:00:00")), -4 * 3600);
        assert_eq!(toronto.offset_at(at("2026-11-01 05:59:59")), -4 * 3600);
        assert_eq!(toronto.offset_at(at("2026-11-01 06:00:00")), -5 * 3600);
        // Southern: DST over the new year.
        let sydney = Rule::parse("AEST-10AEDT,M10.1.0,M4.1.0/3").unwrap();
        assert_eq!(sydney.offset_at(at("2026-01-15 00:00:00")), 11 * 3600);
        assert_eq!(sydney.offset_at(at("2026-07-15 00:00:00")), 10 * 3600);
        // Half-hour DST, quoted names, minutes in offsets.
        let lord_howe = Rule::parse("<+1030>-10:30<+11>-11,M10.1.0,M4.1.0").unwrap();
        assert_eq!(lord_howe.offset_at(at("2026-01-15 00:00:00")), 11 * 3600);
        assert_eq!(
            lord_howe.offset_at(at("2026-07-15 00:00:00")),
            10 * 3600 + 1800
        );
        // RFC 8536's extensions: negative and >24 h change times (Greenland).
        let nuuk = Rule::parse("<-02>2<-01>,M3.5.0/-1,M10.5.0/0").unwrap();
        assert_eq!(nuuk.offset_at(at("2026-07-01 00:00:00")), -3600);
        assert_eq!(nuuk.offset_at(at("2026-01-01 00:00:00")), -7200);
        assert_eq!(Rule::parse("<+0530>-5:30").unwrap().offset_at(0), 19_800);
        assert_eq!(Rule::parse("J60/2").map(|_| ()), None, "no name");
        let julian = Rule::parse("XXX3YYY,J60/0,J300/0").unwrap();
        assert_eq!(
            julian.offset_at(at("2028-03-01 03:00:00")),
            -2 * 3600,
            "J60 is 1 March, leap year or not"
        );
        assert_eq!(julian.offset_at(at("2028-02-29 12:00:00")), -3 * 3600);
    }

    #[test]
    fn malformed_files_are_refused() {
        assert_eq!(Tzif::parse(b""), None);
        assert_eq!(Tzif::parse(b"TZif2"), None);
        assert_eq!(Tzif::parse(b"NotTZif at all, really not"), None);
    }

    /// The system's own files, where it has them (macOS, Linux).
    #[cfg(not(target_os = "android"))]
    #[test]
    fn system_zone_files_read_right() {
        let read = |name: &str| {
            std::fs::read(format!("/usr/share/zoneinfo/{name}"))
                .ok()
                .and_then(|b| Tzif::parse(&b))
        };
        let Some(toronto) = read("America/Toronto") else {
            eprintln!("no /usr/share/zoneinfo here: skipped");
            return;
        };
        assert_eq!(toronto.offset_at(at("2026-07-01 12:00:00")), -4 * 3600);
        assert_eq!(toronto.offset_at(at("2026-01-15 12:00:00")), -5 * 3600);
        assert_eq!(toronto.offset_at(at("2026-03-08 06:59:59")), -5 * 3600);
        assert_eq!(toronto.offset_at(at("2026-03-08 07:00:00")), -4 * 3600);
        // Far past the file's transitions: the footer rule.
        assert_eq!(toronto.offset_at(at("2090-07-01 12:00:00")), -4 * 3600);
        // 2006: DST began in April (before the 2007 US change).
        assert_eq!(toronto.offset_at(at("2006-03-20 12:00:00")), -5 * 3600);
        assert_eq!(
            read("Asia/Kolkata")
                .unwrap()
                .offset_at(at("2026-07-01 00:00:00")),
            19_800
        );
        let lh = read("Australia/Lord_Howe").unwrap();
        assert_eq!(lh.offset_at(at("2026-01-15 00:00:00")), 11 * 3600);
        assert_eq!(lh.offset_at(at("2026-07-15 00:00:00")), 37_800);
        let chatham = read("Pacific/Chatham").unwrap();
        assert_eq!(
            chatham.offset_at(at("2026-01-15 00:00:00")),
            13 * 3600 + 2700
        );
        assert_eq!(
            chatham.offset_at(at("2026-07-15 00:00:00")),
            12 * 3600 + 2700
        );
        assert_eq!(read("UTC").unwrap().offset_at(at("2026-07-01 00:00:00")), 0);
        let paris = read("Europe/Paris").unwrap();
        assert_eq!(paris.offset_at(at("2026-07-01 00:00:00")), 7200);
        assert_eq!(paris.offset_at(at("2026-01-01 00:00:00")), 3600);
    }
}
