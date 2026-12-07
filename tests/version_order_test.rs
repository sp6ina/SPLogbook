// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)
//! STAGE-V141 #9 (D-01): `1.10.0 > 1.9.x` in every distribution channel.
//!
//! A two-digit minor (`1.10.0`) must sort after `1.9.x`; a lexicographic comparison gets it
//! backwards (`"1.10.0" < "1.9.9"`). The updater and the signed manifest are covered by native
//! tests in `src/cloud/updater.rs` (`v141_version_order`). This file covers the packaging
//! channels:
//!
//! * Inno Setup (F-12) — a faithful Rust mirror of the Pascal `CompareSemVer`; the Pascal block
//!   is pinned by SHA-256, so the mirror cannot drift unnoticed. **Model test**: Inno's Pascal
//!   Script is not executed here.
//! * MSI (WiX) — the real ProductVersion derivation from `scripts/build_windows_msi.ps1` is
//!   executed in PowerShell when one is available (always on Windows); Windows Installer
//!   `MajorUpgrade` compares that `major.minor.build` numerically.
//! * DEB / RPM — the real version translation lines of the builders are pinned (and executed in
//!   `bash` on Unix); the translated versions are ordered with models of dpkg `verrevcmp` and
//!   `rpmvercmp`, and with the native `dpkg --compare-versions` / `rpmdev-vercmp` when present.
//!   The builders themselves carry native D-01 canaries run in the pinned build images.
//! * Flatpak — the AppStream `<releases>` list must be newest first in SemVer order.
//!
//! A model test is not a native E2E: native proof lives in the build images (CI).

use std::cmp::Ordering;
use std::fs;

/// D-01 release sequence (ascending).
const SEQUENCE: [&str; 7] = [
    "1.4.0", "1.9.0", "1.9.9", "1.10.0", "1.10.1", "1.14.0", "2.0.0",
];

/// The sequence with prereleases inserted where SemVer 2.0 puts them (ascending).
const SEQUENCE_WITH_PRERELEASES: [&str; 13] = [
    "1.4.0",
    "1.9.0",
    "1.9.9",
    "1.10.0-alpha.1",
    "1.10.0-alpha.9",
    "1.10.0-alpha.10",
    "1.10.0-beta.1",
    "1.10.0-rc.1",
    "1.10.0",
    "1.10.1",
    "1.14.0",
    "2.0.0-alpha.1",
    "2.0.0",
];

fn read(path: &str) -> String {
    fs::read_to_string(path)
        .unwrap_or_else(|e| panic!("cannot read {path}: {e}"))
        .replace("\r\n", "\n")
}

/// Text from the line containing `start` through the end of the line containing `end`.
fn block(source: &str, start: &str, end: &str) -> String {
    let from = source
        .find(start)
        .unwrap_or_else(|| panic!("`{start}` not found"));
    let to_marker = from
        + source[from..]
            .find(end)
            .unwrap_or_else(|| panic!("`{end}` not found after `{start}`"));
    let after = to_marker + end.len();
    let to = after + source[after..].find('\n').unwrap_or(source.len() - after);
    source[from..to].to_string()
}

fn sha256_hex(data: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(data)
        .iter()
        .fold(String::new(), |mut hex, byte| {
            use std::fmt::Write as _;
            let _ = write!(hex, "{byte:02x}");
            hex
        })
}

/// Every adjacent pair of an ascending list must compare `Less` (and `Greater` reversed);
/// every element equals itself.
fn assert_ascending(name: &str, items: &[String], compare: impl Fn(&str, &str) -> Ordering) {
    for (index, older) in items.iter().enumerate() {
        assert_eq!(
            compare(older, older),
            Ordering::Equal,
            "{name}: {older} == {older}"
        );
        for newer in &items[index + 1..] {
            assert_eq!(
                compare(older, newer),
                Ordering::Less,
                "{name}: {older} must sort before {newer}"
            );
            assert_eq!(
                compare(newer, older),
                Ordering::Greater,
                "{name}: {newer} must sort after {older}"
            );
        }
    }
}

#[test]
fn d01_lexicographic_order_is_wrong_for_a_two_digit_minor() {
    // Why D-01 exists: plain string order puts 1.10.0 and 1.14.0 before 1.9.x.
    let mut sorted = SEQUENCE.to_vec();
    sorted.sort_unstable();
    assert_ne!(
        sorted, SEQUENCE,
        "string order must differ from the release order"
    );
    assert!("1.10.0" < "1.9.9");
    assert!("1.10.0-1" < "1.9.9-1");

    let mut by_semver = SEQUENCE_WITH_PRERELEASES.to_vec();
    by_semver.reverse();
    by_semver.sort_by_key(|v| semver::Version::parse(v).unwrap());
    assert_eq!(
        by_semver, SEQUENCE_WITH_PRERELEASES,
        "SemVer 2.0 reference order"
    );
}

// ======================================================================================
// Inno Setup (F-12): mirror of the Pascal `CompareSemVer`
// ======================================================================================

const INNO_SCRIPT: &str = "installer/windows/inno/SPLogbook.iss";
/// SHA-256 of the Pascal block `function ExtractNextToken(` .. end of `CompareSemVer` (LF).
/// A change to the Pascal code must be reflected in the mirror below and in this pin.
const INNO_COMPARE_BLOCK_SHA256: &str =
    "3800c2270c23bbaf4aade4cd145e9a18e27aa7c17424d3c217db5ebff9daa5f6";

/// Pascal `ExtractNextToken(var S; Delim)`.
fn inno_extract_next_token(rest: &mut String, delim: char) -> String {
    if let Some(position) = rest.find(delim) {
        let token = rest[..position].to_string();
        *rest = rest[position + delim.len_utf8()..].to_string();
        token
    } else {
        std::mem::take(rest)
    }
}

/// Pascal `IsAllDigits`.
fn inno_is_all_digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

/// Pascal `CompareNumericStrings`: leading zeros stripped, longer wins, then `CompareStr`.
fn inno_compare_numeric_strings(a: &str, b: &str) -> Ordering {
    let strip = |s: &str| -> String {
        let mut value = s.to_string();
        while value.len() > 1 && value.starts_with('0') {
            value.remove(0);
        }
        value
    };
    let (a, b) = (strip(a), strip(b));
    a.len().cmp(&b.len()).then_with(|| a.cmp(&b))
}

/// Pascal `ComparePreRelease`.
fn inno_compare_prerelease(pre1: &str, pre2: &str) -> Ordering {
    match (pre1.is_empty(), pre2.is_empty()) {
        (true, true) => return Ordering::Equal,
        (true, false) => return Ordering::Greater,
        (false, true) => return Ordering::Less,
        (false, false) => {}
    }
    let (mut rest1, mut rest2) = (pre1.to_string(), pre2.to_string());
    while !rest1.is_empty() || !rest2.is_empty() {
        if rest1.is_empty() {
            return Ordering::Less;
        }
        if rest2.is_empty() {
            return Ordering::Greater;
        }
        let token1 = inno_extract_next_token(&mut rest1, '.');
        let token2 = inno_extract_next_token(&mut rest2, '.');
        let order = match (inno_is_all_digits(&token1), inno_is_all_digits(&token2)) {
            (true, true) => inno_compare_numeric_strings(&token1, &token2),
            (true, false) => Ordering::Less,
            (false, true) => Ordering::Greater,
            (false, false) => token1.cmp(&token2),
        };
        if order != Ordering::Equal {
            return order;
        }
    }
    Ordering::Equal
}

/// Pascal `CompareSemVer`.
fn inno_compare_semver(v1: &str, v2: &str) -> Ordering {
    let normalize = |v: &str| -> (String, String) {
        // Pascal `Trim` removes spaces and control characters.
        let mut s = v.trim_matches(|c: char| c <= ' ').to_string();
        if s.starts_with('v') || s.starts_with('V') {
            s.remove(0);
        }
        if let Some(plus) = s.find('+') {
            s.truncate(plus);
        }
        match s.find('-') {
            Some(dash) => (s[..dash].to_string(), s[dash + 1..].to_string()),
            None => (s, String::new()),
        }
    };
    let (mut core1, pre1) = normalize(v1);
    let (mut core2, pre2) = normalize(v2);
    for _ in 0..3 {
        let mut token1 = inno_extract_next_token(&mut core1, '.');
        let mut token2 = inno_extract_next_token(&mut core2, '.');
        if !inno_is_all_digits(&token1) {
            token1 = "0".into();
        }
        if !inno_is_all_digits(&token2) {
            token2 = "0".into();
        }
        let order = inno_compare_numeric_strings(&token1, &token2);
        if order != Ordering::Equal {
            return order;
        }
    }
    inno_compare_prerelease(&pre1, &pre2)
}

#[test]
fn d01_inno_pascal_compare_block_is_pinned_and_used_for_the_downgrade_check() {
    let iss = read(INNO_SCRIPT);
    let pascal = block(
        &iss,
        "function ExtractNextToken(",
        "  Result := ComparePreRelease(Pre1, Pre2);\nend;",
    );
    assert_eq!(
        sha256_hex(pascal.as_bytes()),
        INNO_COMPARE_BLOCK_SHA256,
        "the Pascal CompareSemVer changed: update the Rust mirror in this file and the pin"
    );
    // Downgrade block: an installed version newer than this installer stops the setup.
    assert!(iss.contains("CompareSemVer(InstalledVer, '{#AppVersion}') > 0"));
    assert!(!iss.contains("InstalledVer > '{#AppVersion}'"));
    assert!(!iss.contains("CompareStr(InstalledVer"));
}

#[test]
fn d01_inno_compare_semver_orders_the_sequence_numerically() {
    let ordered: Vec<String> = SEQUENCE_WITH_PRERELEASES
        .iter()
        .map(ToString::to_string)
        .collect();
    assert_ascending("Inno CompareSemVer", &ordered, inno_compare_semver);

    // The mirror agrees with the semver crate on every pair.
    for a in SEQUENCE_WITH_PRERELEASES {
        for b in SEQUENCE_WITH_PRERELEASES {
            assert_eq!(
                inno_compare_semver(a, b),
                semver::Version::parse(a)
                    .unwrap()
                    .cmp(&semver::Version::parse(b).unwrap()),
                "{a} vs {b}"
            );
        }
    }

    // Required D-01 cases, with the `v` prefix and build metadata the setup accepts.
    assert_eq!(inno_compare_semver("1.10.0", "1.9.9"), Ordering::Greater);
    assert_eq!(inno_compare_semver("v1.10.0", "1.9.9"), Ordering::Greater);
    assert_eq!(inno_compare_semver("V1.9.9", "v1.10.0"), Ordering::Less);
    assert_eq!(inno_compare_semver("1.10.0-rc.1", "1.10.0"), Ordering::Less);
    assert_eq!(
        inno_compare_semver("1.9.9", "1.10.0-alpha.1"),
        Ordering::Less
    );
    assert_eq!(
        inno_compare_semver("1.10.0+build.7", "v1.10.0"),
        Ordering::Equal
    );
    assert_eq!(inno_compare_semver(" 1.10.0 ", "1.10.0"), Ordering::Equal);
}

#[test]
fn d01_inno_accepts_the_upgrade_and_blocks_the_downgrade() {
    // `CompareSemVer(InstalledVer, '{#AppVersion}') > 0` blocks the setup.
    let blocked = |installed: &str, installer: &str| {
        inno_compare_semver(installed, installer) == Ordering::Greater
    };
    assert!(
        !blocked("1.9.9", "1.10.0"),
        "upgrade 1.9.9 -> 1.10.0 is accepted"
    );
    assert!(
        blocked("1.10.0", "1.9.9"),
        "downgrade 1.10.0 -> 1.9.9 is blocked"
    );
    assert!(
        !blocked("1.10.0", "1.10.0"),
        "repair of the same version is allowed"
    );
    assert!(
        !blocked("1.10.0-rc.1", "1.10.0"),
        "rc -> release is an upgrade"
    );
    assert!(blocked("1.14.0", "1.10.1"));
    assert!(!blocked("1.4.0", "2.0.0"));
}

// ======================================================================================
// MSI (WiX): ProductVersion derivation of scripts/build_windows_msi.ps1
// ======================================================================================

const MSI_BUILDER: &str = "scripts/build_windows_msi.ps1";
const MSI_PACKAGE: &str = "installer/windows/msi/Package.wxs";
const MSI_VERSION_REGEX: &str =
    r"^(?<major>\d+)\.(?<minor>\d+)\.(?<patch>\d+)(?:-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z.-]+)?$";

/// Windows Installer `ProductVersion` (`major.minor.build`), compared field by field.
type ProductVersion = (u32, u32, u32);

/// Model of the derivation: `None` when the builder rejects the version.
fn msi_product_version_model(version: &str) -> Option<ProductVersion> {
    let re = regex::Regex::new(MSI_VERSION_REGEX).unwrap();
    let caps = re.captures(version.trim())?;
    let number = |name: &str| caps[name].parse::<u32>().ok();
    let (major, minor, patch) = (number("major")?, number("minor")?, number("patch")?);
    (major <= 255 && minor <= 255 && patch <= 65535).then_some((major, minor, patch))
}

fn parse_product_version(text: &str) -> ProductVersion {
    let parts: Vec<u32> = text
        .split('.')
        .map(|p| {
            p.parse()
                .unwrap_or_else(|_| panic!("bad ProductVersion `{text}`"))
        })
        .collect();
    assert_eq!(
        parts.len(),
        3,
        "ProductVersion `{text}` must be major.minor.build"
    );
    (parts[0], parts[1], parts[2])
}

/// Versions given to the real derivation, with the expected ProductVersion (`None` = rejected).
const MSI_CASES: [(&str, Option<ProductVersion>); 13] = [
    ("1.4.0", Some((1, 4, 0))),
    ("1.9.0", Some((1, 9, 0))),
    ("1.9.9", Some((1, 9, 9))),
    ("1.10.0", Some((1, 10, 0))),
    ("1.10.1", Some((1, 10, 1))),
    ("1.14.0", Some((1, 14, 0))),
    ("2.0.0", Some((2, 0, 0))),
    ("1.10.0-rc.1", Some((1, 10, 0))),
    ("1.9.9+build.7", Some((1, 9, 9))),
    ("1.256.0", None),
    ("256.0.0", None),
    ("1.9.65536", None),
    ("1.10", None),
];

/// Runs the derivation lines copied verbatim from the builder in PowerShell and returns
/// `version -> ProductVersion` (`None` = the builder threw). `None` overall when no PowerShell
/// is installed.
fn run_msi_derivation_in_powershell() -> Option<Vec<(String, Option<String>)>> {
    use base64::Engine as _;

    let source = read(MSI_BUILDER);
    let derivation = block(
        &source,
        "$displayVersion = if",
        "$msiProductVersion = \"$majorNum.$minorNum.$patchNum\"",
    );
    let versions = MSI_CASES
        .iter()
        .map(|(v, _)| format!("'{v}'"))
        .collect::<Vec<_>>()
        .join(", ");
    let script = format!(
        "$ErrorActionPreference = 'Stop'\n\
         function Get-D01MsiVersion([string]$Version) {{\n\
         $pkg = [pscustomobject]@{{ version = $Version }}\n\
         {derivation}\n\
         return $msiProductVersion\n\
         }}\n\
         foreach ($v in @({versions})) {{\n\
         try {{ $r = Get-D01MsiVersion $v; Write-Output \"D01|$v|$r\" }}\n\
         catch {{ Write-Output \"D01|$v|REJECTED\" }}\n\
         }}\n"
    );
    let utf16: Vec<u8> = script.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let encoded = base64::engine::general_purpose::STANDARD.encode(utf16);
    let candidates: &[&str] = if cfg!(windows) {
        &["powershell.exe", "pwsh"]
    } else {
        &["pwsh"]
    };
    for shell in candidates {
        let Ok(output) = std::process::Command::new(shell)
            .args(["-NoProfile", "-NonInteractive", "-EncodedCommand", &encoded])
            .output()
        else {
            continue;
        };
        assert!(
            output.status.success(),
            "{shell} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let stdout = String::from_utf8_lossy(&output.stdout);
        let results: Vec<(String, Option<String>)> = stdout
            .lines()
            .filter_map(|line| line.trim().strip_prefix("D01|"))
            .map(|line| {
                let (version, result) = line.split_once('|').expect("D01|version|result");
                let result = (result != "REJECTED").then(|| result.to_string());
                (version.to_string(), result)
            })
            .collect();
        assert_eq!(results.len(), MSI_CASES.len(), "{shell} output:\n{stdout}");
        return Some(results);
    }
    None
}

#[test]
fn d01_msi_product_version_is_numeric_and_major_upgrade_blocks_downgrades() {
    let source = read(MSI_BUILDER);
    assert!(
        source.contains(&format!("$displayVersion -notmatch '{MSI_VERSION_REGEX}'")),
        "the SemVer pattern of the MSI builder changed: update this test"
    );
    for required in [
        "$majorNum = [int]$Matches['major']",
        "$minorNum = [int]$Matches['minor']",
        "$patchNum = [int]$Matches['patch']",
        "if ($majorNum -gt 255 -or $minorNum -gt 255 -or $patchNum -gt 65535) {",
    ] {
        assert!(
            source.contains(required),
            "MSI builder must contain `{required}`"
        );
    }
    let package = read(MSI_PACKAGE);
    assert!(package.contains("Version=\"$(var.MsiProductVersion)\""));
    assert!(package.contains("<MajorUpgrade"));
    assert!(package.contains("DowngradeErrorMessage="));
    assert!(
        !package.contains("AllowDowngrades=\"yes\""),
        "downgrades must stay blocked"
    );

    // Model (always) — the expected derivation.
    for (version, expected) in MSI_CASES {
        assert_eq!(msi_product_version_model(version), expected, "{version}");
    }

    // Native PowerShell execution of the real lines (always on Windows).
    match run_msi_derivation_in_powershell() {
        Some(results) => {
            for ((version, expected), (ran, actual)) in MSI_CASES.iter().zip(&results) {
                assert_eq!(*version, ran.as_str());
                assert_eq!(
                    actual.as_deref().map(parse_product_version),
                    *expected,
                    "PowerShell derivation of {version}"
                );
            }
            println!(
                "D-01 MSI: derivation executed in PowerShell ({} cases)",
                results.len()
            );
        }
        None => {
            if cfg!(windows) {
                panic!("PowerShell must be available on Windows");
            }
            println!("D-01 MSI: SKIP native PowerShell execution (no pwsh); model checked only");
        }
    }

    // Windows Installer compares ProductVersion field by field as numbers.
    let ordered: Vec<(u32, u32, u32)> = SEQUENCE
        .iter()
        .map(|v| msi_product_version_model(v).unwrap())
        .collect();
    assert!(ordered.windows(2).all(|w| w[0] < w[1]), "{ordered:?}");
    let upgrade_allowed = |installed: &str, package: &str| {
        msi_product_version_model(package).unwrap() >= msi_product_version_model(installed).unwrap()
    };
    assert!(
        upgrade_allowed("1.9.9", "1.10.0"),
        "1.9.9 -> 1.10.0 is a major upgrade"
    );
    assert!(
        !upgrade_allowed("1.10.0", "1.9.9"),
        "1.10.0 -> 1.9.9 hits DowngradeErrorMessage"
    );
    // The ProductVersion strings themselves would sort wrongly as text.
    assert!("1.10.0" < "1.9.9");
}

// ======================================================================================
// DEB / RPM: version translation of the builders + dpkg / rpm ordering
// ======================================================================================

const DEB_BUILDER: &str = "scripts/build_linux_deb.sh";
const RPM_BUILDER: &str = "scripts/build_linux_rpm.sh";

const DEB_TRANSLATION: &str = r#"BASE_VERSION="${PRODUCT_VERSION%%-*}"
PRERELEASE="${PRODUCT_VERSION#*-}"
if [ "${PRERELEASE}" = "${PRODUCT_VERSION}" ]; then
    # Stable release (no SemVer pre-release part): plain upstream version.
    PRERELEASE=""
fi
if [ -n "${PRERELEASE}" ]; then
DEBIAN_VERSION="${BASE_VERSION}~${PRERELEASE}-${DEB_REVISION}"
else
DEBIAN_VERSION="${BASE_VERSION}-${DEB_REVISION}"
fi"#;

const RPM_TRANSLATION: &str = r#"BASE_VERSION="${PRODUCT_VERSION%%-*}"
PRERELEASE="${PRODUCT_VERSION#*-}"
if [ "${PRERELEASE}" = "${PRODUCT_VERSION}" ]; then
    # Stable release (no SemVer pre-release part).
    PRERELEASE=""
fi
RPM_VERSION="${BASE_VERSION}"
if [ -n "${RPM_RELEASE_OVERRIDE}" ]; then
    RPM_RELEASE="${RPM_RELEASE_OVERRIDE}"
elif [ -n "${PRERELEASE}" ]; then
    RPM_RELEASE="0.1.${PRERELEASE}"
else
    RPM_RELEASE="1"
fi
RPM_RELEASE="${RPM_RELEASE//-/.}""#;

/// `BASE_VERSION="${PRODUCT_VERSION%%-*}"`, `PRERELEASE="${PRODUCT_VERSION#*-}"`.
fn split_product_version(product: &str) -> (&str, &str) {
    product.split_once('-').unwrap_or((product, ""))
}

/// Model of `DEB_TRANSLATION` with `DEB_REVISION=1`.
fn deb_version(product: &str) -> String {
    match split_product_version(product) {
        (base, "") => format!("{base}-1"),
        (base, pre) => format!("{base}~{pre}-1"),
    }
}

/// Model of `RPM_TRANSLATION` without `RPM_RELEASE` override: `version-release`.
fn rpm_evr(product: &str) -> String {
    match split_product_version(product) {
        (base, "") => format!("{base}-1"),
        (base, pre) => format!("{base}-0.1.{}", pre.replace('-', ".")),
    }
}

/// dpkg `order()`.
fn dpkg_order(c: Option<u8>) -> i32 {
    match c {
        None => 0,
        Some(b'~') => -1,
        Some(c) if c.is_ascii_digit() => 0,
        Some(c) if c.is_ascii_alphabetic() => i32::from(c),
        Some(c) => i32::from(c) + 256,
    }
}

/// dpkg `verrevcmp()` (lib/dpkg/version.c).
fn dpkg_verrevcmp(a: &str, b: &str) -> i32 {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    let (mut i, mut j) = (0, 0);
    let digit = |s: &[u8], k: usize| s.get(k).is_some_and(u8::is_ascii_digit);
    while i < a.len() || j < b.len() {
        let mut first_diff = 0;
        while (i < a.len() && !digit(a, i)) || (j < b.len() && !digit(b, j)) {
            let (ac, bc) = (dpkg_order(a.get(i).copied()), dpkg_order(b.get(j).copied()));
            if ac != bc {
                return ac - bc;
            }
            i += 1;
            j += 1;
        }
        while a.get(i) == Some(&b'0') {
            i += 1;
        }
        while b.get(j) == Some(&b'0') {
            j += 1;
        }
        while digit(a, i) && digit(b, j) {
            if first_diff == 0 {
                first_diff = i32::from(a[i]) - i32::from(b[j]);
            }
            i += 1;
            j += 1;
        }
        if digit(a, i) {
            return 1;
        }
        if digit(b, j) {
            return -1;
        }
        if first_diff != 0 {
            return first_diff;
        }
    }
    0
}

/// `dpkg --compare-versions` for versions without an epoch: upstream, then revision.
fn dpkg_compare(a: &str, b: &str) -> Ordering {
    let split = |v: &str| -> (String, String) {
        v.rsplit_once('-')
            .map_or((v.to_string(), String::new()), |(u, r)| {
                (u.to_string(), r.to_string())
            })
    };
    let ((ua, ra), (ub, rb)) = (split(a), split(b));
    let result = match dpkg_verrevcmp(&ua, &ub) {
        0 => dpkg_verrevcmp(&ra, &rb),
        other => other,
    };
    result.cmp(&0)
}

/// rpm `rpmvercmp()` (rpmio/rpmvercmp.c).
fn rpmvercmp(a: &str, b: &str) -> Ordering {
    if a == b {
        return Ordering::Equal;
    }
    let (a, b) = (a.as_bytes(), b.as_bytes());
    let (mut i, mut j) = (0, 0);
    let separator = |c: u8| !c.is_ascii_alphanumeric() && c != b'~' && c != b'^';
    while i < a.len() || j < b.len() {
        while i < a.len() && separator(a[i]) {
            i += 1;
        }
        while j < b.len() && separator(b[j]) {
            j += 1;
        }
        let (ca, cb) = (a.get(i).copied(), b.get(j).copied());
        if ca == Some(b'~') || cb == Some(b'~') {
            if ca != Some(b'~') {
                return Ordering::Greater;
            }
            if cb != Some(b'~') {
                return Ordering::Less;
            }
            i += 1;
            j += 1;
            continue;
        }
        if ca == Some(b'^') || cb == Some(b'^') {
            if ca.is_none() {
                return Ordering::Less;
            }
            if cb.is_none() {
                return Ordering::Greater;
            }
            if ca != Some(b'^') {
                return Ordering::Greater;
            }
            if cb != Some(b'^') {
                return Ordering::Less;
            }
            i += 1;
            j += 1;
            continue;
        }
        if ca.is_none() || cb.is_none() {
            break;
        }
        let (start_a, start_b) = (i, j);
        let numeric = a[i].is_ascii_digit();
        let class = |c: u8| {
            if numeric {
                c.is_ascii_digit()
            } else {
                c.is_ascii_alphabetic()
            }
        };
        while i < a.len() && class(a[i]) {
            i += 1;
        }
        while j < b.len() && class(b[j]) {
            j += 1;
        }
        if start_b == j {
            return if numeric {
                Ordering::Greater
            } else {
                Ordering::Less
            };
        }
        let (mut x, mut y) = (&a[start_a..i], &b[start_b..j]);
        if numeric {
            while x.first() == Some(&b'0') {
                x = &x[1..];
            }
            while y.first() == Some(&b'0') {
                y = &y[1..];
            }
            if x.len() != y.len() {
                return x.len().cmp(&y.len());
            }
        }
        match x.cmp(y) {
            Ordering::Equal => {}
            other => return other,
        }
    }
    match (i < a.len(), j < b.len()) {
        (false, false) => Ordering::Equal,
        (true, _) => Ordering::Greater,
        (false, true) => Ordering::Less,
    }
}

/// `rpmdev-vercmp` on `version-release` (no epoch).
fn rpm_compare(a: &str, b: &str) -> Ordering {
    let ((va, ra), (vb, rb)) = (
        a.rsplit_once('-').expect("version-release"),
        b.rsplit_once('-').expect("version-release"),
    );
    rpmvercmp(va, vb).then_with(|| rpmvercmp(ra, rb))
}

#[test]
fn d01_deb_and_rpm_translation_lines_are_pinned() {
    let deb = read(DEB_BUILDER);
    assert!(
        deb.contains(DEB_TRANSLATION),
        "the DEB version translation changed: update the model in this file"
    );
    assert!(deb.contains("DEB_REVISION=\"${DEB_REVISION:-1}\""));
    let rpm = read(RPM_BUILDER);
    assert!(
        rpm.contains(RPM_TRANSLATION),
        "the RPM version translation changed: update the model in this file"
    );
    assert!(rpm.contains("RPM_RELEASE_OVERRIDE=\"${RPM_RELEASE:-}\""));

    // STAGE-V141 #9: the RPM self-check compares against this build's base version (it was
    // pinned to 1.4.0, which failed every prerelease of another version).
    assert!(rpm.contains("vercmp_is \"${CURRENT_EVR}\" \"${BASE_VERSION}-1\" 12"));
    assert!(!rpm.contains("vercmp_is \"${CURRENT_EVR}\" \"1.4.0"));
    // Native D-01 canaries in the pinned build images.
    for canary in [
        "vercmp_is \"1.10.0-1\" \"1.9.9-1\" 11",
        "vercmp_is \"1.10.0-0.1.rc.1\" \"1.9.9-1\" 11",
        "vercmp_is \"1.10.0-0.1.rc.1\" \"1.10.0-1\" 12",
        "vercmp_is \"1.14.0-1\" \"1.10.1-1\" 11",
    ] {
        assert!(rpm.contains(canary), "RPM builder must contain `{canary}`");
    }
    for canary in [
        "dpkg --compare-versions \"1.10.0-1\" gt \"1.9.9-1\"",
        "dpkg --compare-versions \"1.10.0~rc.1-1\" gt \"1.9.9-1\"",
        "dpkg --compare-versions \"1.10.0~rc.1-1\" lt \"1.10.0-1\"",
        "dpkg --compare-versions \"1.14.0-1\" gt \"1.10.1-1\"",
    ] {
        assert!(deb.contains(canary), "DEB builder must contain `{canary}`");
    }

    // Model of the translation.
    assert_eq!(deb_version("1.10.0"), "1.10.0-1");
    assert_eq!(deb_version("1.10.0-rc.1"), "1.10.0~rc.1-1");
    assert_eq!(deb_version("1.9.9"), "1.9.9-1");
    assert_eq!(rpm_evr("1.10.0"), "1.10.0-1");
    assert_eq!(rpm_evr("1.10.0-rc.1"), "1.10.0-0.1.rc.1");
    assert_eq!(rpm_evr("1.10.0-alpha.1-x"), "1.10.0-0.1.alpha.1.x");
}

#[test]
fn d01_dpkg_and_rpm_models_order_the_translated_sequence() {
    let debs: Vec<String> = SEQUENCE_WITH_PRERELEASES
        .iter()
        .map(|v| deb_version(v))
        .collect();
    assert_ascending("dpkg", &debs, dpkg_compare);
    let rpms: Vec<String> = SEQUENCE_WITH_PRERELEASES
        .iter()
        .map(|v| rpm_evr(v))
        .collect();
    assert_ascending("rpm", &rpms, rpm_compare);

    // Upgrade 1.9.9 -> 1.10.0 accepted, downgrade rejected (as the package managers see it).
    assert_eq!(
        dpkg_compare(&deb_version("1.10.0"), &deb_version("1.9.9")),
        Ordering::Greater
    );
    assert_eq!(
        dpkg_compare(&deb_version("1.9.9"), &deb_version("1.10.0")),
        Ordering::Less
    );
    assert_eq!(
        rpm_compare(&rpm_evr("1.10.0"), &rpm_evr("1.9.9")),
        Ordering::Greater
    );
    assert_eq!(
        rpm_compare(&rpm_evr("1.9.9"), &rpm_evr("1.10.0")),
        Ordering::Less
    );

    // Model sanity against well-known package manager results.
    assert_eq!(dpkg_compare("1.0~rc1-1", "1.0-1"), Ordering::Less);
    assert_eq!(dpkg_compare("1.0-1", "1.0+b1-1"), Ordering::Less);
    assert_eq!(dpkg_compare("1.0a-1", "1.0-1"), Ordering::Greater);
    assert_eq!(rpmvercmp("1.0~rc1", "1.0"), Ordering::Less);
    assert_eq!(rpmvercmp("1.0^git1", "1.0"), Ordering::Greater);
    assert_eq!(rpmvercmp("1.0a", "1.0"), Ordering::Greater);
    assert_eq!(rpmvercmp("1.010", "1.9"), Ordering::Greater);
    assert_eq!(rpmvercmp("2.0", "2_0"), Ordering::Equal);
}

/// Executes the real translation lines in bash and compares with the model.
#[cfg(unix)]
#[test]
fn d01_deb_and_rpm_translation_lines_execute_like_the_model() {
    let run = |translation: &str, print: &str, product: &str| -> String {
        let script = format!(
            "set -eu\nPRODUCT_VERSION=\"$1\"\nDEB_REVISION=1\nRPM_RELEASE_OVERRIDE=\n{translation}\nprintf '%s\\n' {print}\n"
        );
        let output = std::process::Command::new("bash")
            .args(["-c", &script, "bash", product])
            .output()
            .expect("bash is required on Unix");
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap().trim().to_string()
    };
    for product in SEQUENCE_WITH_PRERELEASES {
        assert_eq!(
            run(DEB_TRANSLATION, "\"${DEBIAN_VERSION}\"", product),
            deb_version(product),
            "DEB {product}"
        );
        assert_eq!(
            run(
                RPM_TRANSLATION,
                "\"${RPM_VERSION}-${RPM_RELEASE}\"",
                product
            ),
            rpm_evr(product),
            "RPM {product}"
        );
    }
}

/// Native `dpkg --compare-versions` / `rpmdev-vercmp`, when installed, agree with the models.
#[cfg(unix)]
#[test]
fn d01_native_package_managers_agree_with_the_models_when_present() {
    use std::process::Command;

    let debs: Vec<String> = SEQUENCE_WITH_PRERELEASES
        .iter()
        .map(|v| deb_version(v))
        .collect();
    if Command::new("dpkg").arg("--version").output().is_ok() {
        for pair in debs.windows(2) {
            for (a, op, b) in [(&pair[0], "lt", &pair[1]), (&pair[1], "gt", &pair[0])] {
                let status = Command::new("dpkg")
                    .args(["--compare-versions", a, op, b])
                    .status()
                    .unwrap();
                assert!(status.success(), "dpkg --compare-versions {a} {op} {b}");
            }
        }
        println!(
            "D-01 DEB: native dpkg --compare-versions agrees ({} pairs)",
            debs.len() - 1
        );
    } else {
        println!("D-01 DEB: SKIP native dpkg (not installed); model checked only");
    }

    let rpms: Vec<String> = SEQUENCE_WITH_PRERELEASES
        .iter()
        .map(|v| rpm_evr(v))
        .collect();
    if Command::new("rpmdev-vercmp")
        .arg("1-1")
        .arg("1-1")
        .output()
        .is_ok()
    {
        for pair in rpms.windows(2) {
            let code = Command::new("rpmdev-vercmp")
                .args([&pair[0], &pair[1]])
                .status()
                .unwrap()
                .code();
            assert_eq!(code, Some(12), "rpmdev-vercmp {} {}", pair[0], pair[1]);
        }
        println!(
            "D-01 RPM: native rpmdev-vercmp agrees ({} pairs)",
            rpms.len() - 1
        );
    } else {
        println!("D-01 RPM: SKIP native rpmdev-vercmp (not installed); model checked only");
    }
}

// ======================================================================================
// Flatpak: AppStream <releases> newest first
// ======================================================================================

const METAINFO: &str = "installer/linux/flatpak/io.github.sp6ina.SPLogbook.metainfo.xml";

fn release_versions(metainfo: &str) -> Vec<String> {
    let re = regex::Regex::new(r#"<release\s+version="([^"]+)""#).unwrap();
    re.captures_iter(metainfo)
        .map(|c| c[1].to_string())
        .collect()
}

/// AppStream requires `<releases>` newest first; the order is SemVer, never text.
fn newest_first(versions: &[String]) -> bool {
    versions.windows(2).all(|w| {
        semver::Version::parse(&w[0]).expect("SemVer release")
            > semver::Version::parse(&w[1]).expect("SemVer release")
    })
}

#[test]
fn d01_flatpak_metainfo_releases_are_newest_first_in_semver_order() {
    let versions = release_versions(&read(METAINFO));
    assert!(versions.len() >= 3, "metainfo releases: {versions:?}");
    assert!(
        newest_first(&versions),
        "metainfo <releases> order: {versions:?}"
    );
    for version in &versions {
        assert!(
            semver::Version::parse(version).is_ok(),
            "release `{version}` is not SemVer"
        );
    }

    // The check accepts a two-digit minor at the top and rejects the string order.
    let future: Vec<String> = ["1.14.0", "1.10.1", "1.10.0", "1.9.9", "1.9.0", "1.4.0"]
        .iter()
        .map(ToString::to_string)
        .collect();
    assert!(newest_first(&future));
    let mut by_text = future.clone();
    by_text.sort_unstable_by(|a, b| b.cmp(a));
    assert_eq!(by_text[0], "1.9.9", "text order would put 1.9.9 on top");
    assert!(!newest_first(&by_text), "text order must be rejected");
}
