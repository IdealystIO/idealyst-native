//! Cross-platform capability → permission expansion.
//!
//! # The hybrid model
//!
//! A platform permission is two separable facts:
//!
//! 1. **The requirement** — the manifest entry / plist key / entitlement
//!    that must exist. Mechanical, platform-specific, and the *library*
//!    knows it. The `microphone` SDK knows it needs `RECORD_AUDIO` and an
//!    `NSMicrophoneUsageDescription` key.
//! 2. **The justification** — the user-facing reason string the OS shows
//!    in its prompt. Policy, app-specific, and only the *app author* can
//!    write it well.
//!
//! So a library declares the capability it needs (auto-discovered from the
//! dependency graph, the same way SDK Kotlin sources are), and the app
//! declares the reason:
//!
//! ```toml
//! # in an SDK's Cargo.toml — the requirement
//! [package.metadata.idealyst]
//! capabilities = ["microphone"]
//!
//! # in the app's Cargo.toml — the justification
//! [package.metadata.idealyst.app.permissions]
//! microphone = "Record voice notes"
//! ```
//!
//! [`discover`] walks the build wrapper's `cargo metadata` and collects
//! every declared capability; [`resolve`] expands them into per-platform
//! artifacts, pulling each reason from the app block or falling back to a
//! generic default **with a loud warning** (a generic iOS usage string
//! risks App Store rejection — the default is a stopgap, not a
//! destination).

use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;

use anyhow::{Context, Result};
use serde_json::Value;

/// One known capability and how it maps onto each platform.
pub struct Capability {
    /// The name SDKs/apps write in TOML. Lowercase, hyphen-free.
    pub name: &'static str,
    /// iOS `Info.plist` usage-description key (its value is the reason).
    pub ios_plist_key: Option<&'static str>,
    /// macOS `Info.plist` usage-description key.
    pub macos_plist_key: Option<&'static str>,
    /// The macOS service runs only for an app bundle, though it has no
    /// usage-description key to say so: UserNotifications refuses a
    /// process without a bundle identifier. A capability with a
    /// `macos_plist_key` needs a bundle anyway; this covers the rest.
    pub macos_needs_bundle: bool,
    /// macOS hardened-runtime entitlement, consumed when the `.app` is
    /// codesigned. Carried here so a future signing step is correct by
    /// construction; unsigned dev builds rely on the plist key alone.
    pub macos_entitlement: Option<&'static str>,
    /// iOS entitlements with array values, `(key, values)`. Signed into the
    /// app, so automatic signing adds the matching capability to the
    /// provisioning profile.
    pub ios_entitlements: &'static [(&'static str, &'static [&'static str])],
    /// iOS entitlements with string values, `(key, value)`, signed in
    /// like the array-valued ones.
    pub ios_string_entitlements: &'static [(&'static str, &'static str)],
    /// Android `<uses-permission>` names.
    pub android_permissions: &'static [&'static str],
    /// Fully-qualified Android `<service>` class this capability needs
    /// injected into `<application>` (e.g. a foreground service). `None`
    /// for capabilities that need no service. The service class is shipped
    /// as runtime Kotlin by the SDK that declares the capability.
    pub android_service: Option<&'static str>,
    /// Reason used when the app supplied none. Deliberately generic.
    pub default_reason: &'static str,
}

/// The registry. **Adding a row is how you support a new capability** —
/// this is the single place platform knowledge lives, so an SDK author
/// declares `capabilities = ["microphone"]` and never repeats the
/// per-platform key names. Keep names lowercase + hyphen-free.
pub const REGISTRY: &[Capability] = &[
    Capability {
        name: "microphone",
        ios_plist_key: Some("NSMicrophoneUsageDescription"),
        macos_plist_key: Some("NSMicrophoneUsageDescription"),
        macos_needs_bundle: false,
        macos_entitlement: Some("com.apple.security.device.audio-input"),
        ios_entitlements: &[],
        ios_string_entitlements: &[],
        android_permissions: &["android.permission.RECORD_AUDIO"],
        android_service: None,
        default_reason: "This app uses the microphone to capture audio.",
    },
    Capability {
        name: "camera",
        ios_plist_key: Some("NSCameraUsageDescription"),
        macos_plist_key: Some("NSCameraUsageDescription"),
        macos_needs_bundle: false,
        macos_entitlement: Some("com.apple.security.device.camera"),
        ios_entitlements: &[],
        ios_string_entitlements: &[],
        android_permissions: &["android.permission.CAMERA"],
        android_service: None,
        default_reason: "This app uses the camera.",
    },
    // Screen capture via MediaProjection. Android needs the two
    // foreground-service permissions AND a started mediaProjection foreground
    // service (the `android_service` below) before `getMediaProjection` — see
    // the screen-recorder SDK's RustScreenCaptureHelper. Consent itself is a
    // runtime Activity-result dialog, so there's no iOS plist key / macOS
    // entitlement here (iOS ReplayKit / macOS ScreenCaptureKit prompt at
    // runtime too). Declared by the `screen-recorder` SDK.
    Capability {
        name: "screen_capture",
        ios_plist_key: None,
        macos_plist_key: None,
        macos_needs_bundle: false,
        macos_entitlement: None,
        ios_entitlements: &[],
        ios_string_entitlements: &[],
        android_permissions: &[
            "android.permission.FOREGROUND_SERVICE",
            "android.permission.FOREGROUND_SERVICE_MEDIA_PROJECTION",
        ],
        android_service: Some("io.idealyst.screenrecorder.MediaProjectionService"),
        default_reason: "This app captures the screen.",
    },
    // Outbound network access. Android gates it behind a (normal, no-prompt)
    // permission that must be in the manifest; iOS/macOS don't gate outbound
    // network, so there's no plist key and no user-facing reason. Declared by
    // the `net` SDK so every networking app gets it automatically.
    Capability {
        name: "internet",
        ios_plist_key: None,
        macos_plist_key: None,
        macos_needs_bundle: false,
        macos_entitlement: None,
        ios_entitlements: &[],
        ios_string_entitlements: &[],
        android_permissions: &[
            "android.permission.INTERNET",
            "android.permission.ACCESS_NETWORK_STATE",
        ],
        android_service: None,
        default_reason: "",
    },
    // Local notifications. iOS authorization is a runtime prompt
    // (UNUserNotificationCenter), so there's no plist usage key; Android 13+
    // gates posting behind the runtime `POST_NOTIFICATIONS` permission.
    // Declared by the `notifications` SDK.
    Capability {
        name: "notifications",
        ios_plist_key: None,
        macos_plist_key: None,
        macos_needs_bundle: true,
        macos_entitlement: None,
        ios_entitlements: &[],
        ios_string_entitlements: &[],
        android_permissions: &["android.permission.POST_NOTIFICATIONS"],
        android_service: None,
        default_reason: "This app sends you notifications.",
    },
    // Remote push (APNs): the `aps-environment` entitlement, without which
    // `registerForRemoteNotifications` fails. `development` is what Xcode
    // writes too: exporting an archive for distribution re-signs it with
    // the distribution profile's `production`. The app declares it (an app
    // that only posts local notifications must not demand the push
    // capability on its provisioning profile); `notifications::push_token`
    // reads the token.
    Capability {
        name: "push",
        ios_plist_key: None,
        macos_plist_key: None,
        macos_needs_bundle: true,
        macos_entitlement: None,
        ios_entitlements: &[],
        ios_string_entitlements: &[("aps-environment", "development")],
        android_permissions: &[],
        android_service: None,
        default_reason: "",
    },
    // Device location (when-in-use). iOS/macOS show the reason string from the
    // plist usage key; Android gates fine+coarse location behind runtime
    // permissions. Background ("Always") location is a superset the app opts
    // into separately (`location_background`). Declared by the `location` SDK.
    Capability {
        name: "location",
        ios_plist_key: Some("NSLocationWhenInUseUsageDescription"),
        macos_plist_key: Some("NSLocationUsageDescription"),
        macos_needs_bundle: false,
        macos_entitlement: Some("com.apple.security.personal-information.location"),
        ios_entitlements: &[],
        ios_string_entitlements: &[],
        android_permissions: &[
            "android.permission.ACCESS_FINE_LOCATION",
            "android.permission.ACCESS_COARSE_LOCATION",
        ],
        android_service: None,
        default_reason: "This app uses your location.",
    },
    // Location with the app in the background. No SDK declares it: an app that
    // reads its position there opts in, in its own `[package.metadata.idealyst]
    // capabilities`, so other `location` users ask for nothing they don't use
    // (store review asks for a reason). The foreground permissions it builds
    // on are included. iOS shows this reason on the "Always" prompt.
    Capability {
        name: "location_background",
        ios_plist_key: Some("NSLocationAlwaysAndWhenInUseUsageDescription"),
        macos_plist_key: None,
        macos_needs_bundle: false,
        macos_entitlement: None,
        ios_entitlements: &[],
        ios_string_entitlements: &[],
        android_permissions: &[
            "android.permission.ACCESS_FINE_LOCATION",
            "android.permission.ACCESS_COARSE_LOCATION",
            "android.permission.ACCESS_BACKGROUND_LOCATION",
        ],
        android_service: None,
        default_reason: "This app uses your location, also in the background.",
    },
    // Haptic feedback. Android needs the (normal, no-prompt) `VIBRATE`
    // permission in the manifest; iOS/macOS need none. Declared by `haptics`.
    Capability {
        name: "haptics",
        ios_plist_key: None,
        macos_plist_key: None,
        macos_needs_bundle: false,
        macos_entitlement: None,
        ios_entitlements: &[],
        ios_string_entitlements: &[],
        android_permissions: &["android.permission.VIBRATE"],
        android_service: None,
        default_reason: "",
    },
    // Network reachability monitoring. Android reads connectivity state behind
    // the (normal, no-prompt) `ACCESS_NETWORK_STATE` permission; iOS/macOS
    // gate nothing. Declared by the `connectivity` SDK. (An app that also
    // pulls `net` already gets this via the `internet` capability; declaring
    // it here keeps `connectivity` self-contained.)
    Capability {
        name: "network_state",
        ios_plist_key: None,
        macos_plist_key: None,
        macos_needs_bundle: false,
        macos_entitlement: None,
        ios_entitlements: &[],
        ios_string_entitlements: &[],
        android_permissions: &["android.permission.ACCESS_NETWORK_STATE"],
        android_service: None,
        default_reason: "",
    },
    // Reading NFC tags. Android gates the radio behind the (normal, no-prompt)
    // `NFC` permission. iOS shows the plist reason on its scan sheet and
    // needs the Core NFC entitlement; `TAG` covers both NFCTagReaderSession
    // and NFCNDEFReaderSession (Xcode rejects a separate `NDEF` value). The
    // macOS entitlement lets a sandboxed app reach PC/SC readers. Declared by
    // the `nfc` SDK.
    Capability {
        name: "nfc",
        ios_plist_key: Some("NFCReaderUsageDescription"),
        macos_plist_key: None,
        macos_needs_bundle: false,
        macos_entitlement: Some("com.apple.security.smartcard"),
        ios_entitlements: &[("com.apple.developer.nfc.readersession.formats", &["TAG"])],
        ios_string_entitlements: &[],
        android_permissions: &["android.permission.NFC"],
        android_service: None,
        default_reason: "This app reads NFC tags.",
    },
];

/// Look up a capability by the name an SDK declared.
pub fn lookup(name: &str) -> Option<&'static Capability> {
    REGISTRY.iter().find(|c| c.name == name)
}

/// A capability requested by one or more crates in the dependency graph.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredCapability {
    /// The capability name as declared.
    pub name: String,
    /// The crate(s) whose metadata declared it — surfaced in the build
    /// report so an auto-added permission is never anonymous.
    pub requested_by: Vec<String>,
}

/// Walk `manifest_path`'s `cargo metadata` and collect every capability
/// declared under `[package.metadata.idealyst].capabilities`.
///
/// `manifest_path` should be the standalone build wrapper's `Cargo.toml`
/// so the package set is exactly the app's dependency closure (the same
/// reason the Kotlin-runtime discovery walks the wrapper, not the app).
pub fn discover(manifest_path: &Path) -> Result<Vec<DiscoveredCapability>> {
    let output = Command::new("cargo")
        // Cargo reads `.cargo/config.toml` (registries among it) from the
        // working directory up, not from the manifest's.
        .current_dir(manifest_path.parent().unwrap_or(Path::new(".")))
        .args(["metadata", "--format-version", "1"])
        .arg("--manifest-path")
        .arg(manifest_path)
        .output()
        .with_context(|| format!("run cargo metadata for {}", manifest_path.display()))?;
    if !output.status.success() {
        anyhow::bail!(
            "cargo metadata failed for {}: {}",
            manifest_path.display(),
            String::from_utf8_lossy(&output.stderr)
        );
    }
    let json: Value =
        serde_json::from_slice(&output.stdout).context("parse cargo metadata json")?;
    Ok(collect(&json))
}

/// The pure core of [`discover`], split out so it's unit-testable against
/// a synthetic metadata document without invoking cargo.
fn collect(metadata: &Value) -> Vec<DiscoveredCapability> {
    let mut by_name: BTreeMap<String, Vec<String>> = BTreeMap::new();
    if let Some(packages) = metadata.get("packages").and_then(|p| p.as_array()) {
        for pkg in packages {
            let pkg_name = pkg.get("name").and_then(|n| n.as_str()).unwrap_or("?");
            let Some(caps) = pkg
                .pointer("/metadata/idealyst/capabilities")
                .and_then(|v| v.as_array())
            else {
                continue;
            };
            for cap in caps {
                if let Some(cap) = cap.as_str() {
                    by_name
                        .entry(cap.to_string())
                        .or_default()
                        .push(pkg_name.to_string());
                }
            }
        }
    }
    by_name
        .into_iter()
        .map(|(name, mut requested_by)| {
            requested_by.sort();
            requested_by.dedup();
            DiscoveredCapability { name, requested_by }
        })
        .collect()
}

/// The platform artifacts a set of capabilities expands into, plus the
/// human-facing report + warnings the CLI prints.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Resolved {
    /// iOS `Info.plist` `(key, value)` pairs.
    pub ios_plist: Vec<(String, String)>,
    /// macOS `Info.plist` `(key, value)` pairs.
    pub macos_plist: Vec<(String, String)>,
    /// A declared capability needs the macOS app to run as a `.app`
    /// bundle (see [`Capability::macos_needs_bundle`]).
    pub macos_needs_bundle: bool,
    /// macOS boolean-`true` entitlement keys (for a future signing step).
    pub macos_entitlements: Vec<String>,
    /// iOS array-valued entitlements, `(key, values)`, merged across
    /// capabilities with values deduplicated.
    pub ios_entitlements: Vec<(String, Vec<String>)>,
    /// iOS string-valued entitlements, `(key, value)`; the first
    /// capability to set a key wins.
    pub ios_string_entitlements: Vec<(String, String)>,
    /// Android `<uses-permission>` names.
    pub android_permissions: Vec<String>,
    /// Fully-qualified Android `<service>` class names to inject into
    /// `<application>` (foreground services etc.).
    pub android_services: Vec<String>,
    /// Human lines describing what was bundled + which crate asked, so
    /// auto-added permissions are visible in the build output.
    pub report: Vec<String>,
    /// Loud warnings: generic-reason fallback, unknown capability.
    pub warnings: Vec<String>,
}

/// Expand discovered capabilities into platform artifacts, resolving each
/// reason from `app_reasons` (capability name → reason string) or the
/// registry default. Unknown capabilities are warned about and skipped —
/// the build never blocks on a permission.
pub fn resolve(
    discovered: &[DiscoveredCapability],
    app_reasons: &BTreeMap<String, String>,
) -> Resolved {
    let mut out = Resolved::default();
    for d in discovered {
        let requesters = d.requested_by.join(", ");
        let Some(cap) = lookup(&d.name) else {
            out.warnings.push(format!(
                "unknown capability `{}` (requested by {}) — no permission mapping, ignored. \
                 Known: {}",
                d.name,
                requesters,
                REGISTRY
                    .iter()
                    .map(|c| c.name)
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
            continue;
        };

        // A reason is only meaningful for capabilities that surface a
        // user-facing iOS/macOS usage-description prompt. Permissions with
        // no plist key (e.g. Android `INTERNET`, a normal no-prompt
        // permission) need none — don't demand or warn about one.
        let needs_reason = cap.ios_plist_key.is_some() || cap.macos_plist_key.is_some();
        let reason = if !needs_reason {
            String::new()
        } else {
            // An app override wins; otherwise the registry default, and a
            // loud warning because a generic reason is a stopgap.
            match app_reasons.get(&d.name) {
                Some(r) => r.clone(),
                None => {
                    out.warnings.push(format!(
                        "capability `{}` (requested by {}) has no reason string — using a generic \
                         default. Add `[package.metadata.idealyst.app.permissions]` with `{} = \"…\"`; \
                         generic iOS usage strings risk App Store rejection.",
                        d.name, requesters, d.name
                    ));
                    cap.default_reason.to_string()
                }
            }
        };

        if let Some(k) = cap.ios_plist_key {
            out.ios_plist.push((k.to_string(), reason.clone()));
        }
        if let Some(k) = cap.macos_plist_key {
            out.macos_plist.push((k.to_string(), reason.clone()));
        }
        out.macos_needs_bundle |= cap.macos_needs_bundle;
        if let Some(e) = cap.macos_entitlement {
            out.macos_entitlements.push(e.to_string());
        }
        for (key, values) in cap.ios_entitlements {
            let entry = match out.ios_entitlements.iter_mut().find(|(k, _)| k == key) {
                Some(entry) => entry,
                None => {
                    out.ios_entitlements.push((key.to_string(), Vec::new()));
                    out.ios_entitlements.last_mut().expect("just pushed")
                }
            };
            for v in *values {
                if !entry.1.iter().any(|e| e == v) {
                    entry.1.push(v.to_string());
                }
            }
        }
        for (key, value) in cap.ios_string_entitlements {
            if !out.ios_string_entitlements.iter().any(|(k, _)| k == key) {
                out.ios_string_entitlements.push((key.to_string(), value.to_string()));
            }
        }
        for p in cap.android_permissions {
            out.android_permissions.push((*p).to_string());
        }
        if let Some(svc) = cap.android_service {
            out.android_services.push(svc.to_string());
        }
        out.report
            .push(format!("{} (requested by {})", d.name, requesters));
    }
    // Two crates requesting the same capability would otherwise double the
    // Android permission / entitlement / service; dedup defensively.
    out.android_permissions.sort();
    out.android_permissions.dedup();
    out.android_services.sort();
    out.android_services.dedup();
    out.macos_entitlements.sort();
    out.macos_entitlements.dedup();
    out
}

/// A complete iOS entitlements plist from array-valued entitlements
/// (`(key, values)`, e.g. associated domains plus capability entitlements)
/// and string-valued ones (`(key, value)`, e.g. `aps-environment`), for
/// code signing. `None` when there are none: a build that needs no
/// entitlement gets no entitlements file, so its provisioning profile is not
/// asked for a capability it doesn't use.
pub fn entitlements_plist(arrays: &[(String, Vec<String>)], strings: &[(String, String)]) -> Option<String> {
    if arrays.is_empty() && strings.is_empty() {
        return None;
    }
    let esc = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let mut body: String = arrays
        .iter()
        .map(|(key, values)| {
            let items: String =
                values.iter().map(|v| format!("        <string>{}</string>\n", esc(v))).collect();
            format!("    <key>{}</key>\n    <array>\n{items}    </array>\n", esc(key))
        })
        .collect();
    for (key, value) in strings {
        body.push_str(&format!("    <key>{}</key>\n    <string>{}</string>\n", esc(key), esc(value)));
    }
    Some(format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \
         \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <plist version=\"1.0\">\n<dict>\n{body}</dict>\n</plist>\n"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn reasons(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn collect_reads_capabilities_and_merges_requesters() {
        let metadata = json!({
            "packages": [
                { "name": "microphone", "metadata": { "idealyst": { "capabilities": ["microphone"] } } },
                { "name": "some-cam-sdk", "metadata": { "idealyst": { "capabilities": ["camera", "microphone"] } } },
                { "name": "unrelated", "metadata": { "idealyst": { "android": {} } } },
                { "name": "no-metadata" },
            ]
        });
        let discovered = collect(&metadata);
        // Sorted by name (BTreeMap): camera, microphone.
        assert_eq!(discovered.len(), 2);
        assert_eq!(discovered[0].name, "camera");
        assert_eq!(discovered[0].requested_by, vec!["some-cam-sdk"]);
        assert_eq!(discovered[1].name, "microphone");
        // Both crates that asked for microphone, deduped + sorted.
        assert_eq!(
            discovered[1].requested_by,
            vec!["microphone", "some-cam-sdk"]
        );
    }

    #[test]
    fn collect_empty_when_no_packages() {
        assert!(collect(&json!({})).is_empty());
    }

    #[test]
    fn resolve_uses_app_reason_when_present() {
        let discovered = vec![DiscoveredCapability {
            name: "microphone".into(),
            requested_by: vec!["microphone".into()],
        }];
        let r = resolve(&discovered, &reasons(&[("microphone", "Record voice notes")]));
        assert_eq!(
            r.ios_plist,
            vec![(
                "NSMicrophoneUsageDescription".to_string(),
                "Record voice notes".to_string()
            )]
        );
        assert_eq!(
            r.android_permissions,
            vec!["android.permission.RECORD_AUDIO".to_string()]
        );
        assert_eq!(
            r.macos_entitlements,
            vec!["com.apple.security.device.audio-input".to_string()]
        );
        // No fallback warning when the app supplied a reason.
        assert!(r.warnings.is_empty());
        assert_eq!(r.report.len(), 1);
    }

    #[test]
    fn resolve_falls_back_to_default_reason_and_warns() {
        let discovered = vec![DiscoveredCapability {
            name: "microphone".into(),
            requested_by: vec!["microphone".into()],
        }];
        let r = resolve(&discovered, &BTreeMap::new());
        assert_eq!(r.ios_plist[0].0, "NSMicrophoneUsageDescription");
        assert_eq!(r.ios_plist[0].1, "This app uses the microphone to capture audio.");
        assert_eq!(r.warnings.len(), 1, "must warn about the generic reason");
        assert!(r.warnings[0].contains("App Store"));
    }

    #[test]
    fn resolve_internet_adds_android_perms_without_reason_warning() {
        let discovered = vec![DiscoveredCapability {
            name: "internet".into(),
            requested_by: vec!["net".into()],
        }];
        let r = resolve(&discovered, &BTreeMap::new());
        assert!(r
            .android_permissions
            .contains(&"android.permission.INTERNET".to_string()));
        // No plist key → no usage-description, no missing-reason warning.
        assert!(r.ios_plist.is_empty());
        assert!(r.warnings.is_empty(), "internet must not warn: {:?}", r.warnings);
    }

    #[test]
    fn resolve_screen_capture_adds_fgs_perms_and_service() {
        let discovered = vec![DiscoveredCapability {
            name: "screen_capture".into(),
            requested_by: vec!["screen-recorder".into()],
        }];
        let r = resolve(&discovered, &BTreeMap::new());
        // The two foreground-service permissions, no plist key.
        assert!(r
            .android_permissions
            .contains(&"android.permission.FOREGROUND_SERVICE".to_string()));
        assert!(r
            .android_permissions
            .contains(&"android.permission.FOREGROUND_SERVICE_MEDIA_PROJECTION".to_string()));
        assert!(r.ios_plist.is_empty());
        // The mediaProjection foreground service is emitted for the manifest.
        assert_eq!(
            r.android_services,
            vec!["io.idealyst.screenrecorder.MediaProjectionService".to_string()]
        );
        // No plist key → no missing-reason warning.
        assert!(r.warnings.is_empty(), "screen_capture must not warn: {:?}", r.warnings);
    }

    #[test]
    fn resolve_nfc_adds_android_permission_ios_entitlement_and_reason() {
        let discovered = vec![DiscoveredCapability {
            name: "nfc".into(),
            requested_by: vec!["nfc".into()],
        }];
        let r = resolve(&discovered, &reasons(&[("nfc", "Scan equipment tags")]));
        assert_eq!(r.android_permissions, vec!["android.permission.NFC".to_string()]);
        assert_eq!(
            r.ios_plist,
            vec![("NFCReaderUsageDescription".to_string(), "Scan equipment tags".to_string())]
        );
        assert_eq!(
            r.ios_entitlements,
            vec![(
                "com.apple.developer.nfc.readersession.formats".to_string(),
                vec!["TAG".to_string()]
            )]
        );
        assert_eq!(r.macos_entitlements, vec!["com.apple.security.smartcard".to_string()]);
        assert!(r.macos_plist.is_empty(), "macOS has no NFC usage string");
        assert!(r.warnings.is_empty());
    }

    #[test]
    fn entitlements_plist_merges_entries_and_is_none_when_empty() {
        assert!(entitlements_plist(&[], &[]).is_none());
        let plist = entitlements_plist(
            &[
                ("com.apple.developer.associated-domains".into(), vec!["applinks:example.com".into()]),
                ("com.apple.developer.nfc.readersession.formats".into(), vec!["TAG".into()]),
            ],
            &[("aps-environment".into(), "development".into())],
        )
        .unwrap();
        assert!(plist.contains("    <key>aps-environment</key>\n    <string>development</string>\n"));
        assert!(plist.starts_with("<?xml"));
        assert!(plist.contains(
            "    <key>com.apple.developer.associated-domains</key>\n    <array>\n        \
             <string>applinks:example.com</string>\n    </array>\n"
        ));
        assert!(plist.contains("<key>com.apple.developer.nfc.readersession.formats</key>"));
        assert!(plist.contains("<string>TAG</string>"));
        assert!(plist.ends_with("</dict>\n</plist>\n"));
    }

    /// Remote push is the app's opt-in, and brings the `aps-environment`
    /// entitlement `registerForRemoteNotifications` needs; local
    /// notifications alone don't.
    #[test]
    fn push_adds_the_aps_environment_entitlement() {
        let sdk = json!({ "name": "notifications", "metadata": { "idealyst": { "capabilities": ["notifications"] } } });
        let local = resolve(&collect(&json!({ "packages": [sdk] })), &reasons(&[]));
        assert!(local.ios_string_entitlements.is_empty());

        let app = json!({ "name": "chat", "metadata": { "idealyst": { "capabilities": ["push"] } } });
        let push = resolve(&collect(&json!({ "packages": [sdk, app] })), &reasons(&[]));
        assert_eq!(push.ios_string_entitlements, vec![("aps-environment".to_string(), "development".to_string())]);
        assert!(push.warnings.is_empty(), "no reason string to ask for: {:?}", push.warnings);
    }

    /// Background location is the app's opt-in: the app declares it, and
    /// `location` alone brings neither its Android permission nor its iOS key.
    #[test]
    fn background_location_is_only_for_the_app_that_declares_it() {
        const BACKGROUND: &str = "android.permission.ACCESS_BACKGROUND_LOCATION";
        let sdk = json!({ "name": "location", "metadata": { "idealyst": { "capabilities": ["location"] } } });
        let plain = resolve(&collect(&json!({ "packages": [sdk] })), &reasons(&[("location", "x")]));
        assert!(!plain.android_permissions.iter().any(|p| p == BACKGROUND));
        assert!(plain.ios_plist.iter().all(|(k, _)| !k.contains("Always")));

        let app = json!({ "name": "agent", "metadata": { "idealyst": { "capabilities": ["location_background"] } } });
        let both = resolve(
            &collect(&json!({ "packages": [sdk, app] })),
            &reasons(&[("location", "Find the tablet"), ("location_background", "Find a lost tablet")]),
        );
        assert_eq!(
            both.android_permissions,
            vec![
                BACKGROUND.to_string(),
                "android.permission.ACCESS_COARSE_LOCATION".to_string(),
                "android.permission.ACCESS_FINE_LOCATION".to_string(),
            ]
        );
        assert!(both.ios_plist.contains(&(
            "NSLocationAlwaysAndWhenInUseUsageDescription".to_string(),
            "Find a lost tablet".to_string()
        )));
        assert!(both.warnings.is_empty(), "{:?}", both.warnings);
    }

    #[test]
    fn resolve_warns_and_skips_unknown_capability() {
        let discovered = vec![DiscoveredCapability {
            name: "telepathy".into(),
            requested_by: vec!["psychic-sdk".into()],
        }];
        let r = resolve(&discovered, &BTreeMap::new());
        assert!(r.ios_plist.is_empty());
        assert!(r.android_permissions.is_empty());
        assert_eq!(r.warnings.len(), 1);
        assert!(r.warnings[0].contains("unknown capability"));
    }

    #[test]
    fn resolve_dedups_android_permission_across_requesters() {
        // Same capability surfaced once (already merged by `collect`),
        // but resolve must still be idempotent on its own output shape.
        let discovered = vec![DiscoveredCapability {
            name: "microphone".into(),
            requested_by: vec!["a".into(), "b".into()],
        }];
        let r = resolve(&discovered, &reasons(&[("microphone", "x")]));
        assert_eq!(r.android_permissions.len(), 1);
    }

    /// Regression for lumitask #2983: `notifications` has no macOS plist
    /// key, so nothing forced the AppKit run into a `.app` and the app ran
    /// bare, with no bundle identifier, which UserNotifications refuses.
    #[test]
    fn regression_notifications_need_a_macos_bundle() {
        let notifications = vec![DiscoveredCapability {
            name: "notifications".into(),
            requested_by: vec!["notifications".into()],
        }];
        let r = resolve(&notifications, &reasons(&[]));
        assert!(r.macos_plist.is_empty(), "no usage key to force a bundle");
        assert!(r.macos_needs_bundle);

        let internet = vec![DiscoveredCapability { name: "internet".into(), requested_by: vec!["net".into()] }];
        assert!(!resolve(&internet, &reasons(&[])).macos_needs_bundle);
    }
}
