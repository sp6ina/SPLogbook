#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Copyright (C) 2026 Mariusz Woźniak (SP6INA)
# Budowa pakietu SPLogbook.app i obrazu DMG dla macOS (Apple Silicon).
# Kontrakt: ADR-124, installer/macos/README.md
#
# Użycie: scripts/build_macos_app.sh [katalog_wyjściowy]   (domyślnie dist/)
# SKIP_CARGO_BUILD=1 pomija kompilację i bierze gotową binarkę release.

set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "${REPO_ROOT}"

fail() {
    echo "BLOKER: $*" >&2
    exit 1
}

[[ "$(uname -s)" == "Darwin" ]] || fail "pakiet macOS można zbudować tylko na macOS"
[[ "$(uname -m)" == "arm64" ]] || fail "obsługiwany jest wyłącznie Apple Silicon (arm64)"
[[ "${EUID}" -ne 0 ]] || fail "budowanie z uprawnieniami superużytkownika jest zabronione"

TARGET="aarch64-apple-darwin"
# Pierwszy macOS na Apple Silicon. Ta sama wartość trafia do binarki i do Info.plist.
export MACOSX_DEPLOYMENT_TARGET="11.0"
# AWS-LC zawsze z przypiętych źródeł, jak w CI (D-25/D-35).
export AWS_LC_SYS_USE_SYSTEM=0

OUTPUT_DIR="${1:-${REPO_ROOT}/dist}"
mkdir -p "${OUTPUT_DIR}"
OUTPUT_DIR="$(cd "${OUTPUT_DIR}" && pwd)"

RUST_VERSION="$(sed -n 's/^rust-version = "\(.*\)"$/\1/p' Cargo.toml)"
VERSION="$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -1)"
[[ -n "${RUST_VERSION}" && -n "${VERSION}" ]] || fail "brak wersji w Cargo.toml"

if [[ "${SKIP_CARGO_BUILD:-0}" != "1" ]]; then
    echo "Kompilacja SPLogbook ${VERSION} (${TARGET}, Rust ${RUST_VERSION})..."
    cargo "+${RUST_VERSION}" build --locked --release --target "${TARGET}" --bin SPLogbook
fi
BINARY="${CARGO_TARGET_DIR:-${REPO_ROOT}/target}/${TARGET}/release/SPLogbook"
[[ -f "${BINARY}" ]] || fail "brak pliku wykonywalnego: ${BINARY}"

STAGE="$(mktemp -d "${OUTPUT_DIR}/.staging_macos_XXXXXX")"
trap 'rm -rf "${STAGE}"' EXIT

# 1. Pakiet .app: wyłącznie jawnie wymienione pliki. Hamlib nie jest dołączany (D-26),
#    a splogbook-updater jest pomocnikiem aktualizacji Windows.
IMAGE_ROOT="${STAGE}/image"
CONTENTS="${IMAGE_ROOT}/SPLogbook.app/Contents"
mkdir -p "${CONTENTS}/MacOS" "${CONTENTS}/Resources"
install -m 0755 "${BINARY}" "${CONTENTS}/MacOS/SPLogbook"
install -m 0644 LICENSE "${CONTENTS}/Resources/LICENSE"
sed -e "s/@VERSION@/${VERSION}/g" -e "s/@MINIMUM_SYSTEM@/${MACOSX_DEPLOYMENT_TARGET}/g" \
    installer/macos/Info.plist > "${CONTENTS}/Info.plist"
plutil -lint "${CONTENTS}/Info.plist"

# 2. Ikona .icns z assets/icon.png (źródło ma 256 px, większe warianty pominięto).
ICONSET="${STAGE}/SPLogbook.iconset"
mkdir -p "${ICONSET}"
for size in 16 32 128 256; do
    sips -z "${size}" "${size}" assets/icon.png --out "${ICONSET}/icon_${size}x${size}.png" >/dev/null
done
for size in 16 32 128; do
    double=$((size * 2))
    sips -z "${double}" "${double}" assets/icon.png \
        --out "${ICONSET}/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns "${ICONSET}" -o "${CONTENTS}/Resources/SPLogbook.icns"

# 3. Podpis ad hoc: Apple Silicon nie uruchamia kodu bez podpisu. Nie zastępuje on
#    Developer ID ani notaryzacji (installer/macos/README.md).
codesign --force --sign - --identifier io.github.sp6ina.SPLogbook "${IMAGE_ROOT}/SPLogbook.app"

# 4. Obraz DMG ze skrótem do folderu Aplikacje.
ln -s /Applications "${IMAGE_ROOT}/Applications"
DMG_NAME="SPLogbook-macOS-arm64-${VERSION}.dmg"
hdiutil create -quiet -ov -volname "SPLogbook ${VERSION}" -srcfolder "${IMAGE_ROOT}" \
    -fs HFS+ -format UDZO "${OUTPUT_DIR}/${DMG_NAME}"
(cd "${OUTPUT_DIR}" && shasum -a 256 "${DMG_NAME}" > "${DMG_NAME}.sha256")

echo "Zbudowano ${OUTPUT_DIR}/${DMG_NAME}"
cat "${OUTPUT_DIR}/${DMG_NAME}.sha256"
