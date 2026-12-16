//! Checks that the macOS bundle can never carry a restricted entitlement
//! without the provisioning profile that grants it.
//!
//! Why it matters: `com.apple.developer.usernotifications.communication`
//! (needed by `INFocusStatusCenter`) is restricted. A binary signed with it
//! and no matching `embedded.provisionprofile` is killed by macOS at launch,
//! with no crash report. So the restricted keys live only in
//! `macos/entitlements.focus.plist`, which only the overlay config
//! `macos/focus-release.conf.json` selects, and the overlay is the only place
//! that also puts the profile in the bundle. The base `tauri.conf.json` and
//! `entitlements.plist` (used by every local and unsigned build) carry
//! neither. These tests pin that coupling.

const BASE_ENTITLEMENTS: &str = include_str!("../entitlements.plist");
const FOCUS_ENTITLEMENTS: &str = include_str!("../macos/entitlements.focus.plist");
const OVERLAY: &str = include_str!("../macos/focus-release.conf.json");
const BASE_CONFIG: &str = include_str!("../tauri.conf.json");
const INFO_PLIST: &str = include_str!("../Info.plist");
const PROFILE: &[u8] = include_bytes!("../macos/embedded.provisionprofile");
const RELEASE_WORKFLOW: &str = include_str!("../../.github/workflows/release.yml");
const MACOS_CHECK_WORKFLOW: &str = include_str!("../../.github/workflows/macos-signed-check.yml");
const CI_WORKFLOW: &str = include_str!("../../.github/workflows/ci.yml");

const COMMUNICATION: &str = "com.apple.developer.usernotifications.communication";
const APP_ID: &str = "com.apple.application-identifier";
const TEAM_ID: &str = "com.apple.developer.team-identifier";
const APP_ID_VALUE: &str = "6CF5T9S4B7.com.5060solutions.aria";
const TEAM_VALUE: &str = "6CF5T9S4B7";
const RESTRICTED: [&str; 3] = [COMMUNICATION, APP_ID, TEAM_ID];
const OVERLAY_ARG: &str = "src-tauri/macos/focus-release.conf.json";

/// Every `<key>` of a plist, in order.
fn keys(plist: &str) -> Vec<String> {
    plist
        .split("<key>")
        .skip(1)
        .filter_map(|part| part.split("</key>").next())
        .map(str::to_owned)
        .collect()
}

fn contains(haystack: &[u8], needle: &str) -> bool {
    let n = needle.as_bytes();
    haystack.windows(n.len()).any(|w| w == n)
}

#[test]
fn the_base_entitlements_carry_no_restricted_key() {
    for key in RESTRICTED {
        assert!(
            !BASE_ENTITLEMENTS.contains(key),
            "{key} is in entitlements.plist, which unsigned, ad-hoc and local builds use"
        );
    }
}

#[test]
fn the_base_config_never_selects_the_restricted_entitlements_or_the_profile() {
    assert!(BASE_CONFIG.contains("\"entitlements\": \"entitlements.plist\""));
    assert!(!BASE_CONFIG.contains("entitlements.focus"));
    assert!(!BASE_CONFIG.contains("provisionprofile"));
}

#[test]
fn the_focus_entitlements_add_exactly_the_restricted_keys_to_the_base() {
    let base = keys(BASE_ENTITLEMENTS);
    let focus = keys(FOCUS_ENTITLEMENTS);
    for key in &base {
        assert!(focus.contains(key), "{key} is missing from the focus set");
    }
    let mut added: Vec<String> = focus
        .iter()
        .filter(|k| !base.contains(k))
        .cloned()
        .collect();
    added.sort();
    let mut expected: Vec<String> = RESTRICTED.iter().map(|k| k.to_string()).collect();
    expected.sort();
    assert_eq!(added, expected);
    assert!(FOCUS_ENTITLEMENTS.contains(&format!("<string>{APP_ID_VALUE}</string>")));
    assert!(FOCUS_ENTITLEMENTS.contains(&format!("<string>{TEAM_VALUE}</string>")));
    let after = FOCUS_ENTITLEMENTS.split(COMMUNICATION).nth(1).unwrap();
    assert!(after
        .trim_start_matches("</key>")
        .trim_start()
        .starts_with("<true/>"));
}

#[test]
fn optional_video_has_the_camera_entitlement_and_discloses_both_camera_uses() {
    for plist in [BASE_ENTITLEMENTS, FOCUS_ENTITLEMENTS] {
        assert!(plist.contains("<key>com.apple.security.device.camera</key>\n    <true/>"));
    }
    let purpose = INFO_PLIST
        .split("<key>NSCameraUsageDescription</key>")
        .nth(1)
        .and_then(|s| s.split("</string>").next())
        .unwrap();
    assert!(purpose.contains("video") && purpose.contains("QR code"));
}

/// Bluetooth proximity needs the hardened runtime's Bluetooth resource access
/// (an ordinary entitlement, so it belongs in the base set and travels into the
/// focus set with the rest) and the usage string macOS shows when asking.
#[test]
fn bluetooth_proximity_has_its_entitlement_and_usage_string() {
    const BLUETOOTH: &str = "com.apple.security.device.bluetooth";
    assert!(!RESTRICTED.contains(&BLUETOOTH));
    assert!(keys(BASE_ENTITLEMENTS).iter().any(|k| k == BLUETOOTH));
    assert!(keys(FOCUS_ENTITLEMENTS).iter().any(|k| k == BLUETOOTH));
    assert!(keys(INFO_PLIST)
        .iter()
        .any(|k| k == "NSBluetoothAlwaysUsageDescription"));
}

#[test]
fn the_hardened_runtime_grants_no_code_loading_exceptions_in_either_set() {
    for set in [BASE_ENTITLEMENTS, FOCUS_ENTITLEMENTS] {
        for key in [
            "com.apple.security.cs.disable-library-validation",
            "com.apple.security.cs.allow-unsigned-executable-memory",
            "com.apple.security.cs.allow-dyld-environment-variables",
            "com.apple.security.get-task-allow",
        ] {
            assert!(!set.contains(key), "{key} is granted");
        }
    }
}

/// The profile is a CMS envelope around a plist; the plist is stored in the
/// clear, so its keys and values can be read from the raw bytes.
#[test]
fn the_profile_grants_every_restricted_entitlement_for_this_app() {
    assert!(PROFILE.starts_with(&[0x30, 0x82]), "not a DER CMS envelope");
    assert!(contains(PROFILE, "<key>Entitlements</key>"));
    for key in RESTRICTED {
        assert!(contains(PROFILE, key), "the profile does not grant {key}");
    }
    assert!(contains(PROFILE, APP_ID_VALUE));
    assert!(contains(PROFILE, TEAM_VALUE));
    assert!(contains(PROFILE, "<string>OSX</string>"));
    // A Developer ID profile covers every Mac; a development one would not.
    assert!(contains(PROFILE, "<key>ProvisionsAllDevices</key>"));
}

#[test]
fn the_overlay_ties_the_focus_entitlements_to_the_profile() {
    let overlay: serde_json::Value = serde_json::from_str(OVERLAY).expect("overlay is JSON");
    let mac = &overlay["bundle"]["macOS"];
    assert_eq!(mac["entitlements"], "macos/entitlements.focus.plist");
    assert_eq!(
        mac["files"]["embedded.provisionprofile"],
        "macos/embedded.provisionprofile"
    );
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    assert!(dir.join("macos/entitlements.focus.plist").is_file());
    assert!(dir.join("macos/embedded.provisionprofile").is_file());
}

/// The name and `args:` line of every `tauri-apps/tauri-action` step in a
/// workflow.
fn tauri_action_args(workflow: &str) -> Vec<(String, String)> {
    let mut steps = Vec::new();
    for step in workflow.split("\n      - ").skip(1) {
        if !step.contains("uses: tauri-apps/tauri-action") {
            continue;
        }
        let name = step.lines().next().unwrap_or("").to_owned();
        let args = step
            .lines()
            .map(str::trim)
            .find(|l| l.starts_with("args:"))
            .unwrap_or_else(|| panic!("tauri-action step without args: {name}"))
            .to_owned();
        steps.push((name, args));
    }
    steps
}

#[test]
fn every_release_macos_build_applies_the_overlay_and_nothing_else_does() {
    let steps = tauri_action_args(RELEASE_WORKFLOW);
    assert!(!steps.is_empty(), "no tauri-action step found");
    let mut macos_only = 0;
    for (name, args) in &steps {
        if args.contains("matrix.target") {
            // Shared with Linux and Windows: only the macOS run takes it.
            assert!(
                args.contains(&format!(
                    "runner.os == 'macOS' && ' --config {OVERLAY_ARG}'"
                )),
                "{name}: {args}"
            );
        } else if args.contains("apple-darwin") {
            assert!(
                args.contains(OVERLAY_ARG),
                "a macOS build without the overlay: {name}: {args}"
            );
            macos_only += 1;
        } else {
            panic!("a tauri-action step this test cannot classify: {name}");
        }
    }
    assert!(macos_only > 0, "the universal macOS build is gone");
    // The manual signed check builds the same way, so it must apply it too.
    let manual = tauri_action_args(MACOS_CHECK_WORKFLOW);
    assert!(!manual.is_empty());
    for (name, args) in &manual {
        assert!(args.contains(OVERLAY_ARG), "{name}: {args}");
    }
    assert!(!CI_WORKFLOW.contains("focus-release"));
    assert!(!CI_WORKFLOW.contains("provisionprofile"));
}

#[test]
fn the_manual_signed_check_cannot_publish() {
    assert!(MACOS_CHECK_WORKFLOW.contains("workflow_dispatch:"));
    for forbidden in [
        "tags:",
        "push:",
        "pull_request",
        "tagName",
        "releaseName",
        "releaseDraft",
        "GITHUB_TOKEN",
        "gh release",
        "latest.json",
        "contents: write",
    ] {
        // Comments may name them; configuration may not.
        let used = MACOS_CHECK_WORKFLOW
            .lines()
            .filter(|l| !l.trim_start().starts_with('#'))
            .any(|l| l.contains(forbidden));
        assert!(!used, "the manual check must not use {forbidden}");
    }
}

#[test]
fn the_release_checks_the_signed_bundle_before_the_smoke_launch() {
    let verify = RELEASE_WORKFLOW
        .matches("scripts/verify-macos-bundle.sh")
        .count();
    assert_eq!(verify, 2, "both macOS build jobs verify the bundle");
    assert!(std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../scripts/verify-macos-bundle.sh")
        .is_file());
}

#[test]
fn the_focus_permission_has_a_usage_description() {
    assert!(keys(INFO_PLIST).contains(&"NSFocusStatusUsageDescription".to_string()));
}
