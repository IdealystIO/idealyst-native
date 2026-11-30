//! Windows: ICU, which Windows 10 (1903 and later) ships as `icu.dll` and
//! uses for its own IANA zone support.
//!
//! Loaded when first needed (`LoadLibraryW` + `GetProcAddress`), not
//! linked: an import resolved at load time would keep the whole app from
//! starting on a Windows without `icu.dll`. There, every zone but `UTC`
//! is unknown (`None`).
//!
//! A calendar is opened per lookup: `UCalendar` isn't safe to share
//! between threads, and opening one is cheap next to what callers do
//! with an offset.

use std::ffi::{c_char, c_void};
use std::sync::OnceLock;

type UErrorCode = i32;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn LoadLibraryW(name: *const u16) -> *mut c_void;
    fn GetProcAddress(module: *mut c_void, name: *const c_char) -> *mut c_void;
}

type CanonicalId =
    unsafe extern "C" fn(*const u16, i32, *mut u16, i32, *mut i8, *mut UErrorCode) -> i32;
type Open =
    unsafe extern "C" fn(*const u16, i32, *const c_char, i32, *mut UErrorCode) -> *mut c_void;
type SetMillis = unsafe extern "C" fn(*mut c_void, f64, *mut UErrorCode);
type Get = unsafe extern "C" fn(*const c_void, i32, *mut UErrorCode) -> i32;
type Close = unsafe extern "C" fn(*mut c_void);

struct Icu {
    canonical_id: CanonicalId,
    open: Open,
    set_millis: SetMillis,
    get: Get,
    close: Close,
}

/// ICU's entry points, or `None` without `icu.dll`.
fn icu() -> Option<&'static Icu> {
    static ICU: OnceLock<Option<Icu>> = OnceLock::new();
    ICU.get_or_init(|| unsafe {
        let name: Vec<u16> = "icu.dll\0".encode_utf16().collect();
        let module = LoadLibraryW(name.as_ptr());
        if module.is_null() {
            return None;
        }
        let f = |sym: &std::ffi::CStr| {
            let p = GetProcAddress(module, sym.as_ptr());
            (!p.is_null()).then_some(p)
        };
        Some(Icu {
            canonical_id: std::mem::transmute::<*mut c_void, CanonicalId>(f(
                c"ucal_getCanonicalTimeZoneID",
            )?),
            open: std::mem::transmute::<*mut c_void, Open>(f(c"ucal_open")?),
            set_millis: std::mem::transmute::<*mut c_void, SetMillis>(f(c"ucal_setMillis")?),
            get: std::mem::transmute::<*mut c_void, Get>(f(c"ucal_get")?),
            close: std::mem::transmute::<*mut c_void, Close>(f(c"ucal_close")?),
        })
    })
    .as_ref()
}

const UCAL_GREGORIAN: i32 = 1;
const UCAL_ZONE_OFFSET: i32 = 15;
const UCAL_DST_OFFSET: i32 = 16;

/// ICU's errors are positive; zero and negative (warnings) are success.
fn ok(status: UErrorCode) -> bool {
    status <= 0
}

/// A zone ICU knows, by its name in UTF-16.
#[derive(Debug)]
pub(crate) struct IcuZone(Vec<u16>);

/// The zone `name` (already checked by `valid_name`): `None` unless ICU
/// knows it as a system zone (ICU answers unknown names with "Etc/Unknown"
/// rather than an error, so the canonical lookup is the check).
pub(crate) fn load(name: &str) -> Option<IcuZone> {
    let icu = icu()?;
    let id: Vec<u16> = name.encode_utf16().collect();
    let mut canonical = [0u16; 128];
    let mut system = 0i8;
    let mut status = 0;
    unsafe {
        (icu.canonical_id)(
            id.as_ptr(),
            id.len() as i32,
            canonical.as_mut_ptr(),
            canonical.len() as i32,
            &mut system,
            &mut status,
        );
    }
    (ok(status) && system != 0).then_some(IcuZone(id))
}

impl IcuZone {
    /// Seconds east of UTC at Unix second `t`.
    pub(crate) fn offset_at(&self, t: i64) -> i32 {
        // A zone exists only where ICU loaded.
        let Some(icu) = icu() else { return 0 };
        let mut status = 0;
        unsafe {
            let cal = (icu.open)(
                self.0.as_ptr(),
                self.0.len() as i32,
                c"en_US".as_ptr(),
                UCAL_GREGORIAN,
                &mut status,
            );
            if cal.is_null() {
                return 0;
            }
            (icu.set_millis)(cal, t as f64 * 1000.0, &mut status);
            let zone = (icu.get)(cal, UCAL_ZONE_OFFSET, &mut status);
            let dst = (icu.get)(cal, UCAL_DST_OFFSET, &mut status);
            (icu.close)(cal);
            if ok(status) {
                (zone + dst) / 1000
            } else {
                0
            }
        }
    }
}
