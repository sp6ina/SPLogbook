#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Copyright (C) 2026 Mariusz Woźniak (SP6INA)
# Weryfikacja obrazu DMG z SPLogbook.app (fail-closed). Kontrakt: ADR-124.
#
# Użycie: scripts/verify_macos_app.sh <SPLogbook-macOS-arm64-WERSJA.dmg>
# Skrypt nie otwiera okna programu, nie czyta danych użytkownika i niczego nie instaluje.

set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

fail() {
    echo "BLOKER: $*" >&2
    exit 1
}

[[ $# -eq 1 && -f "$1" ]] || fail "podaj ścieżkę obrazu DMG"
DMG="$(cd "$(dirname "$1")" && pwd)/$(basename "$1")"
VERSION="$(sed -n 's/^version = "\(.*\)"$/\1/p' "${REPO_ROOT}/Cargo.toml" | head -1)"
[[ "$(basename "${DMG}")" == "SPLogbook-macOS-arm64-${VERSION}.dmg" ]] \
    || fail "nazwa obrazu nie odpowiada wersji ${VERSION}"

(cd "$(dirname "${DMG}")" && shasum -a 256 -c "$(basename "${DMG}").sha256") \
    || fail "niezgodna suma SHA-256"
hdiutil verify -quiet "${DMG}" || fail "uszkodzony obraz DMG"

WORK="$(mktemp -d)"
MOUNT="${WORK}/mnt"
mkdir "${MOUNT}"
cleanup() {
    if mount | grep -qF "${MOUNT}"; then
        hdiutil detach -quiet -force "${MOUNT}"
    fi
    rm -rf "${WORK}"
}
trap cleanup EXIT
hdiutil attach -quiet -readonly -nobrowse -noautoopen -mountpoint "${MOUNT}" "${DMG}"

APP="${MOUNT}/SPLogbook.app"
[[ "$(readlink "${MOUNT}/Applications")" == "/Applications" ]] || fail "brak skrótu do Aplikacji"

# Dokładna lista plików: nic więcej i nic mniej (bez Hamlib, bibliotek, baz i kluczy).
EXPECTED="Contents/Info.plist
Contents/MacOS/SPLogbook
Contents/Resources/LICENSE
Contents/Resources/SPLogbook.icns
Contents/_CodeSignature/CodeResources"
ACTUAL="$(cd "${APP}" && find . ! -type d | sed 's|^\./||' | LC_ALL=C sort)"
[[ "${ACTUAL}" == "${EXPECTED}" ]] || fail "nieoczekiwana zawartość pakietu:
${ACTUAL}"
echo "[OK] zawartość pakietu"

plist() { plutil -extract "$1" raw -o - "${APP}/Contents/Info.plist"; }
[[ "$(plist CFBundleIdentifier)" == "io.github.sp6ina.SPLogbook" ]] || fail "zły identyfikator"
[[ "$(plist CFBundleShortVersionString)" == "${VERSION}" ]] || fail "zła wersja w Info.plist"
for key in NSMicrophoneUsageDescription NSLocalNetworkUsageDescription; do
    [[ -n "$(plist "${key}")" ]] || fail "brak ${key}: system zablokuje tę funkcję"
done
echo "[OK] Info.plist"

codesign --verify --strict --deep "${APP}" || fail "nieprawidłowy podpis kodu"
echo "[OK] podpis"

BINARY="${APP}/Contents/MacOS/SPLogbook"
[[ "$(lipo -archs "${BINARY}")" == "arm64" ]] || fail "zła architektura"
MINIMUM="$(vtool -show-build "${BINARY}" | awk '$1 == "minos" { print $2 }')"
[[ "${MINIMUM}" == "$(plist LSMinimumSystemVersion)" ]] \
    || fail "binarka wymaga macOS ${MINIMUM}, a Info.plist podaje $(plist LSMinimumSystemVersion)"
# D-35: wyłącznie biblioteki systemowe. Pierwszy wiersz otool to nazwa pliku.
FOREIGN="$(otool -L "${BINARY}" | tail -n +2 | awk '{ print $1 }' \
    | grep -vE '^(/usr/lib/|/System/Library/Frameworks/)' || true)"
[[ -z "${FOREIGN}" ]] || fail "zależność spoza systemu: ${FOREIGN}"
echo "[OK] arm64, macOS ${MINIMUM}+, tylko biblioteki systemowe"

# `--version` kończy program przed otwarciem bazy, dźwięku, CAT i okna.
REPORTED="$(HOME="${WORK}" "${BINARY}" --version)"
[[ "${REPORTED}" == "SPLogbook ${VERSION}"* ]] || fail "program zgłasza: ${REPORTED}"
echo "[OK] ${REPORTED}"

echo "SUKCES: $(basename "${DMG}")"
