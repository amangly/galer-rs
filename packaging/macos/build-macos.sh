#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT_DIR="$(cd "${SCRIPT_DIR}/../.." && pwd)"

UNIVERSAL=0
SKIP_DMG=0
TARGET_ARCH=""

usage() {
    cat <<'EOF'
Usage: ./packaging/macos/build-macos.sh [OPTIONS]

Builds GALER.app and a drag-to-install macOS .dmg from source on macOS.

Options:
  --universal           Build both arm64 and x86_64 binaries and merge with lipo
  --arch arm64|x86_64   Build for a specific macOS architecture (default: host arch)
  --skip-dmg            Assemble dist/GALER.app without creating a .dmg image
  -h, --help            Show this help message
EOF
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --universal)
            UNIVERSAL=1
            shift
            ;;
        --skip-dmg)
            SKIP_DMG=1
            shift
            ;;
        --arch)
            if [[ $# -lt 2 ]]; then
                echo "Error: --arch requires a value (arm64 or x86_64)." >&2
                exit 1
            fi
            TARGET_ARCH="$2"
            shift 2
            ;;
        -h|--help)
            usage
            exit 0
            ;;
        *)
            echo "Error: unknown option '$1'." >&2
            usage >&2
            exit 1
            ;;
    esac
done

if [[ "$(uname -s)" != "Darwin" ]]; then
    echo "Error: build-macos.sh must be run on macOS (Darwin)." >&2
    exit 1
fi

require_tool() {
    if ! command -v "$1" >/dev/null 2>&1; then
        echo "Error: required tool '$1' not found on PATH." >&2
        exit 1
    fi
}

require_tool cargo
require_tool rustc
require_tool sips
require_tool iconutil
require_tool shasum
if [[ "${SKIP_DMG}" -eq 0 ]]; then
    require_tool hdiutil
fi
if [[ "${UNIVERSAL}" -eq 1 ]]; then
    require_tool lipo
fi

VERSION="$(awk '
    /^\[workspace\.package\]/ { in_pkg = 1; next }
    /^\[/ { in_pkg = 0 }
    in_pkg && /^version[[:space:]]*=/ {
        gsub(/^version[[:space:]]*=[[:space:]]*"/, "")
        gsub(/".*$/, "")
        print
        exit
    }
' "${ROOT_DIR}/Cargo.toml")"

if [[ -z "${VERSION}" ]]; then
    echo "Error: could not read workspace version from ${ROOT_DIR}/Cargo.toml." >&2
    exit 1
fi

HOST_ARCH="$(uname -m)"
if [[ "${UNIVERSAL}" -eq 1 ]]; then
    ARCH_LABEL="universal"
elif [[ -n "${TARGET_ARCH}" ]]; then
    case "${TARGET_ARCH}" in
        arm64|aarch64)
            TARGET_ARCH="arm64"
            TARGET_TRIPLE="aarch64-apple-darwin"
            ARCH_LABEL="arm64"
            ;;
        x86_64|x64)
            TARGET_ARCH="x86_64"
            TARGET_TRIPLE="x86_64-apple-darwin"
            ARCH_LABEL="x64"
            ;;
        *)
            echo "Error: unsupported --arch '${TARGET_ARCH}' (expected arm64 or x86_64)." >&2
            exit 1
            ;;
    esac
else
    case "${HOST_ARCH}" in
        arm64|aarch64)
            ARCH_LABEL="arm64"
            ;;
        x86_64)
            ARCH_LABEL="x64"
            ;;
        *)
            ARCH_LABEL="${HOST_ARCH}"
            ;;
    esac
fi

WORK_DIR="$(mktemp -d "${TMPDIR:-/tmp}/galer-macos-build.XXXXXX")"
cleanup() {
    rm -rf "${WORK_DIR}"
}
trap cleanup EXIT

DIST_DIR="${ROOT_DIR}/dist"
APP_DIR="${DIST_DIR}/GALER.app"
LOGO_PNG="${ROOT_DIR}/assets/galer-logo.png"
PLIST_SRC="${SCRIPT_DIR}/Info.plist"

if [[ ! -f "${LOGO_PNG}" ]]; then
    echo "Error: logo asset not found at ${LOGO_PNG}." >&2
    exit 1
fi
if [[ ! -f "${PLIST_SRC}" ]]; then
    echo "Error: Info.plist template not found at ${PLIST_SRC}." >&2
    exit 1
fi

echo "==> Building GALER v${VERSION} for macOS (${ARCH_LABEL})"

pushd "${ROOT_DIR}" >/dev/null
if [[ "${UNIVERSAL}" -eq 1 ]]; then
    echo "==> Building aarch64-apple-darwin release binaries..."
    cargo build --release --target aarch64-apple-darwin -p galer-desktop -p galer-cli
    echo "==> Building x86_64-apple-darwin release binaries..."
    cargo build --release --target x86_64-apple-darwin -p galer-desktop -p galer-cli

    DESKTOP_BIN="${WORK_DIR}/galer-desktop"
    CLI_BIN="${WORK_DIR}/galer-cli"
    lipo -create \
        "${ROOT_DIR}/target/aarch64-apple-darwin/release/galer-desktop" \
        "${ROOT_DIR}/target/x86_64-apple-darwin/release/galer-desktop" \
        -output "${DESKTOP_BIN}"
    lipo -create \
        "${ROOT_DIR}/target/aarch64-apple-darwin/release/galer-cli" \
        "${ROOT_DIR}/target/x86_64-apple-darwin/release/galer-cli" \
        -output "${CLI_BIN}"
elif [[ -n "${TARGET_ARCH}" ]]; then
    echo "==> Building ${TARGET_TRIPLE} release binaries..."
    cargo build --release --target "${TARGET_TRIPLE}" -p galer-desktop -p galer-cli
    DESKTOP_BIN="${ROOT_DIR}/target/${TARGET_TRIPLE}/release/galer-desktop"
    CLI_BIN="${ROOT_DIR}/target/${TARGET_TRIPLE}/release/galer-cli"
else
    echo "==> Building native (${HOST_ARCH}) release binaries..."
    cargo build --release -p galer-desktop -p galer-cli
    DESKTOP_BIN="${ROOT_DIR}/target/release/galer-desktop"
    CLI_BIN="${ROOT_DIR}/target/release/galer-cli"
fi
popd >/dev/null

echo "==> Generating GALER.icns from assets/galer-logo.png..."
ICONSET_DIR="${WORK_DIR}/GALER.iconset"
ICNS_OUT="${WORK_DIR}/GALER.icns"
mkdir -p "${ICONSET_DIR}"

sips -z 16 16     "${LOGO_PNG}" --out "${ICONSET_DIR}/icon_16x16.png" >/dev/null
sips -z 32 32     "${LOGO_PNG}" --out "${ICONSET_DIR}/icon_16x16@2x.png" >/dev/null
sips -z 32 32     "${LOGO_PNG}" --out "${ICONSET_DIR}/icon_32x32.png" >/dev/null
sips -z 64 64     "${LOGO_PNG}" --out "${ICONSET_DIR}/icon_32x32@2x.png" >/dev/null
sips -z 128 128   "${LOGO_PNG}" --out "${ICONSET_DIR}/icon_128x128.png" >/dev/null
sips -z 256 256   "${LOGO_PNG}" --out "${ICONSET_DIR}/icon_128x128@2x.png" >/dev/null
sips -z 256 256   "${LOGO_PNG}" --out "${ICONSET_DIR}/icon_256x256.png" >/dev/null
sips -z 512 512   "${LOGO_PNG}" --out "${ICONSET_DIR}/icon_256x256@2x.png" >/dev/null
sips -z 512 512   "${LOGO_PNG}" --out "${ICONSET_DIR}/icon_512x512.png" >/dev/null
sips -z 1024 1024 "${LOGO_PNG}" --out "${ICONSET_DIR}/icon_512x512@2x.png" >/dev/null
iconutil -c icns "${ICONSET_DIR}" -o "${ICNS_OUT}"

echo "==> Assembling ${APP_DIR}..."
mkdir -p "${DIST_DIR}"
rm -rf "${APP_DIR}"
mkdir -p "${APP_DIR}/Contents/MacOS" "${APP_DIR}/Contents/Resources"

cp "${DESKTOP_BIN}" "${APP_DIR}/Contents/MacOS/galer-desktop"
cp "${CLI_BIN}" "${APP_DIR}/Contents/MacOS/galer-cli"
chmod +x "${APP_DIR}/Contents/MacOS/galer-desktop" "${APP_DIR}/Contents/MacOS/galer-cli"

cp "${ICNS_OUT}" "${APP_DIR}/Contents/Resources/GALER.icns"
cp "${PLIST_SRC}" "${APP_DIR}/Contents/Info.plist"

if [[ -x /usr/libexec/PlistBuddy ]]; then
    /usr/libexec/PlistBuddy -c "Set :CFBundleShortVersionString ${VERSION}" "${APP_DIR}/Contents/Info.plist"
    /usr/libexec/PlistBuddy -c "Set :CFBundleVersion ${VERSION}" "${APP_DIR}/Contents/Info.plist"
fi

if command -v codesign >/dev/null 2>&1; then
    echo "==> Ad-hoc signing ${APP_DIR}..."
    codesign --force --deep --sign - "${APP_DIR}"
fi

SUMS_FILE="${DIST_DIR}/SHA256SUMS-macos.txt"
rm -f "${SUMS_FILE}"

if [[ "${SKIP_DMG}" -eq 0 ]]; then
    DMG_NAME="GALER-${VERSION}-macos-${ARCH_LABEL}.dmg"
    DMG_PATH="${DIST_DIR}/${DMG_NAME}"
    DMG_STAGE="${WORK_DIR}/dmg-root"
    mkdir -p "${DMG_STAGE}"
    cp -R "${APP_DIR}" "${DMG_STAGE}/GALER.app"
    ln -s /Applications "${DMG_STAGE}/Applications"

    echo "==> Creating ${DMG_PATH}..."
    rm -f "${DMG_PATH}"
    hdiutil create \
        -volname "GALER ${VERSION}" \
        -srcfolder "${DMG_STAGE}" \
        -ov \
        -format UDZO \
        "${DMG_PATH}" >/dev/null

    (
        cd "${DIST_DIR}"
        shasum -a 256 "${DMG_NAME}" > "${SUMS_FILE}"
    )
    echo "==> Done: ${DMG_PATH}"
    echo "==> SHA-256: $(cat "${SUMS_FILE}")"
else
    echo "==> Done (--skip-dmg): ${APP_DIR}"
fi
