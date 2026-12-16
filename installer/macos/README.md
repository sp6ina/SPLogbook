# SPLogbook macOS app (Apple Silicon)

Contract: `ADR-124`. The app is built from source or taken from a CI run. It is not an asset of
the GitHub release and is not listed in the signed release manifest.

## 1. Build and verify

Requirements: a Mac with Apple Silicon, Xcode command line tools and Rust 1.99.0.

```bash
bash scripts/build_macos_app.sh
bash scripts/verify_macos_app.sh dist/SPLogbook-macOS-arm64-1.4.1.dmg
```

`SKIP_CARGO_BUILD=1` packages an existing `aarch64-apple-darwin` release binary. The build script
refuses to run as root, on another system or on an Intel Mac.

## 2. Image contents

```text
SPLogbook.app/Contents/
├── Info.plist                    # from installer/macos/Info.plist
├── MacOS/SPLogbook               # arm64, macOS 11 or newer
├── Resources/LICENSE
├── Resources/SPLogbook.icns      # generated from assets/icon.png
└── _CodeSignature/CodeResources
Applications -> /Applications
```

The bundle contains no Hamlib (D-26), no additional libraries (D-35) and no
`splogbook-updater`, which is a Windows helper. The verifier rejects any other file, a library
outside `/usr/lib` and `/System/Library/Frameworks`, a wrong version, architecture or
minimum system, a missing permission text and an invalid signature.

## 3. Signature

The script signs the app ad hoc, because Apple Silicon does not run unsigned code. An ad-hoc
signature does not identify the publisher:

- An app built on the same Mac starts normally.
- A downloaded image is blocked by Gatekeeper. Check the SHA-256 file first, then allow the app in
  System Settings, Privacy & Security, with **Open Anyway**.
- Each rebuild has a new signature, so macOS can ask again for microphone, local network and
  Keychain access.

Publishing the image needs a Developer ID certificate, the hardened runtime with the
`com.apple.security.device.audio-input` entitlement, and notarization. These belong to the
maintainer and are out of scope here.

## 4. Permissions

| Permission | Used by |
|---|---|
| Microphone | waterfall, QSO recordings, voice keyer recording |
| Local network | network radios, WSJT-X multicast, LAN sync |
| Keychain | service passwords and API keys |

Serial ports need no permission or user group. Choose `/dev/cu.*` devices, not `/dev/tty.*`.

## 5. Hamlib

Hamlib is needed only for a radio or rotator through `rigctld`/`rotctld`:
`brew install hamlib` or `sudo port install hamlib`. An app started from Finder has a short `PATH`,
so the program also searches `/opt/homebrew/bin`, `/usr/local/bin` and `/opt/local/bin`.

## 6. Data and updates

| Data | Location |
|---|---|
| Configuration | `~/.config/splogbook` |
| Databases and reference data | `~/.local/share/splogbook` |

These are the paths of earlier source builds, so existing logs are used without migration.

The program reports a new release but does not replace its own bundle. To update, build or download
the new image, quit SPLogbook and replace `SPLogbook.app` in `Applications`. Deleting the app leaves
the data in place.
