//! Apple (iOS, macOS): CoreFoundation's `CFTimeZone`, the zone database
//! the system itself uses (and updates). Linked directly: three C calls
//! need no binding crate.

use std::ffi::c_void;

type CFTypeRef = *const c_void;

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFStringCreateWithBytes(
        alloc: CFTypeRef,
        bytes: *const u8,
        len: isize,
        encoding: u32,
        external: u8,
    ) -> CFTypeRef;
    fn CFTimeZoneCreateWithName(alloc: CFTypeRef, name: CFTypeRef, try_abbrev: u8) -> CFTypeRef;
    fn CFTimeZoneGetSecondsFromGMT(zone: CFTypeRef, at: f64) -> f64;
    fn CFRelease(cf: CFTypeRef);
}

const UTF8: u32 = 0x0800_0100;
/// Seconds from the Unix epoch to CoreFoundation's (2001-01-01T00:00:00Z).
const CF_EPOCH: f64 = 978_307_200.0;

/// A `CFTimeZone`, released on drop.
pub(crate) struct CfZone(CFTypeRef);

// CFTimeZone is immutable, and CoreFoundation's immutable types may be
// used from any thread.
unsafe impl Send for CfZone {}
unsafe impl Sync for CfZone {}

impl Drop for CfZone {
    fn drop(&mut self) {
        unsafe { CFRelease(self.0) }
    }
}

impl std::fmt::Debug for CfZone {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("CFTimeZone")
    }
}

/// The zone `name` (already checked by `valid_name`): `None` when the
/// system doesn't know it. Abbreviations ("EST") aren't tried: names only.
pub(crate) fn load(name: &str) -> Option<CfZone> {
    unsafe {
        let s = CFStringCreateWithBytes(
            std::ptr::null(),
            name.as_ptr(),
            name.len() as isize,
            UTF8,
            0,
        );
        if s.is_null() {
            return None;
        }
        let zone = CFTimeZoneCreateWithName(std::ptr::null(), s, 0);
        CFRelease(s);
        (!zone.is_null()).then(|| CfZone(zone))
    }
}

impl CfZone {
    /// Seconds east of UTC at Unix second `t`.
    pub(crate) fn offset_at(&self, t: i64) -> i32 {
        unsafe { CFTimeZoneGetSecondsFromGMT(self.0, t as f64 - CF_EPOCH) }.round() as i32
    }
}
