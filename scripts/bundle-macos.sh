#!/bin/bash
set -euo pipefail

# macOS App Bundle Script for Okena
# Usage: ./scripts/bundle-macos.sh [--target <target>] [--bundle-id <id>] [--skip-build] [--dmg]
#
# Identity (optional):
#   MACOS_BUNDLE_ID       CFBundleIdentifier override (default: com.contember.okena).
#                         Also settable with --bundle-id <id>.
# Signing (all optional; without them the bundle is ad-hoc signed):
#   MACOS_SIGN_IDENTITY   Developer ID identity in a keychain, e.g.
#                         "Developer ID Application: Jane Doe (TEAMID1234)".
#                         Signs with the hardened runtime, a secure timestamp
#                         and macos/entitlements.plist.
# Notarization (needs MACOS_SIGN_IDENTITY; one of the two sets):
#   APPLE_API_KEY_PATH, APPLE_API_KEY_ID, APPLE_API_ISSUER_ID
#                         App Store Connect API key (.p8) — what CI uses.
#   MACOS_NOTARY_PROFILE  A notarytool keychain profile, made once with
#                         `xcrun notarytool store-credentials <name>`.
# The app is notarized and stapled before the DMG is made; the DMG is then
# signed, notarized and stapled too, so both install offline.

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PROJECT_ROOT="$(dirname "$SCRIPT_DIR")"

# Defaults
TARGET=""
SKIP_BUILD=false
CREATE_DMG=false
APP_NAME="Okena"
BUNDLE_ID="${MACOS_BUNDLE_ID:-com.contember.okena}"

# Parse arguments
while [[ $# -gt 0 ]]; do
    case $1 in
        --target)
            TARGET="$2"
            shift 2
            ;;
        --bundle-id)
            BUNDLE_ID="$2"
            shift 2
            ;;
        --skip-build)
            SKIP_BUILD=true
            shift
            ;;
        --dmg)
            CREATE_DMG=true
            shift
            ;;
        *)
            echo "Unknown option: $1"
            exit 1
            ;;
    esac
done

# Detect target if not specified
if [[ -z "$TARGET" ]]; then
    ARCH=$(uname -m)
    if [[ "$ARCH" == "arm64" ]]; then
        TARGET="aarch64-apple-darwin"
    else
        TARGET="x86_64-apple-darwin"
    fi
fi

echo "==> Building Okena for macOS"
echo "    Target: $TARGET"

cd "$PROJECT_ROOT"

# Get version from Cargo.toml
VERSION=$(grep -m1 '^version' Cargo.toml | sed 's/.*"\(.*\)".*/\1/')
echo "    Version: $VERSION"
echo "    Bundle ID: $BUNDLE_ID"

# Build if not skipping
if [[ "$SKIP_BUILD" == false ]]; then
    echo "==> Building release binaries..."
    # Separate invocations: cargo unifies features across all packages selected
    # in one invocation, so building these together would enable the `gpui`
    # feature on the daemon's copy of okena-workspace/okena-app-core and link
    # GPUI into the binary that is gated to stay free of it.
    cargo build --release --target "$TARGET" -p okena
    cargo build --release --target "$TARGET" -p okena-daemon
fi

# Verify binary exists (check target-specific path first, then default)
BINARY_PATH="target/$TARGET/release/okena"
if [[ ! -f "$BINARY_PATH" ]]; then
    # Try default release path (when built without --target)
    BINARY_PATH="target/release/okena"
    if [[ ! -f "$BINARY_PATH" ]]; then
        echo "Error: Binary not found"
        echo "Checked: target/$TARGET/release/okena"
        echo "Checked: target/release/okena"
        echo "Run without --skip-build or build first with: cargo build --release"
        exit 1
    fi
    echo "    Using default release binary"
fi

# The GPUI-free daemon binary is built as a sibling of `okena`. Bundle it next
# to `okena` so the app finds it (sibling lookup) instead of falling back to
# `okena --headless`.
DAEMON_BINARY_PATH="$(dirname "$BINARY_PATH")/okena-daemon"
if [[ ! -f "$DAEMON_BINARY_PATH" ]]; then
    echo "Error: Daemon binary not found at $DAEMON_BINARY_PATH"
    echo "Run without --skip-build or build first with: cargo build --release"
    exit 1
fi

# Setup paths
DIST_DIR="$PROJECT_ROOT/dist"
APP_BUNDLE="$DIST_DIR/$APP_NAME.app"
CONTENTS_DIR="$APP_BUNDLE/Contents"
MACOS_DIR="$CONTENTS_DIR/MacOS"
RESOURCES_DIR="$CONTENTS_DIR/Resources"

# Clean and create bundle structure
echo "==> Creating app bundle structure..."
rm -rf "$APP_BUNDLE"
mkdir -p "$MACOS_DIR"
mkdir -p "$RESOURCES_DIR"

# Copy binaries
echo "==> Copying binaries..."
cp "$BINARY_PATH" "$MACOS_DIR/okena"
chmod +x "$MACOS_DIR/okena"
cp "$DAEMON_BINARY_PATH" "$MACOS_DIR/okena-daemon"
chmod +x "$MACOS_DIR/okena-daemon"

# Create Info.plist with version and bundle ID
echo "==> Creating Info.plist..."
sed "s/VERSION/$VERSION/g" "$PROJECT_ROOT/macos/Info.plist" > "$CONTENTS_DIR/Info.plist"
plutil -replace CFBundleIdentifier -string "$BUNDLE_ID" "$CONTENTS_DIR/Info.plist"

# Create icns from PNG icons
echo "==> Creating app icon..."
ICONSET_DIR="$DIST_DIR/AppIcon.iconset"
rm -rf "$ICONSET_DIR"
mkdir -p "$ICONSET_DIR"

# Copy PNG files to iconset with correct naming
cp "$PROJECT_ROOT/assets/app-icon-16.png" "$ICONSET_DIR/icon_16x16.png"
cp "$PROJECT_ROOT/assets/app-icon-32.png" "$ICONSET_DIR/icon_16x16@2x.png"
cp "$PROJECT_ROOT/assets/app-icon-32.png" "$ICONSET_DIR/icon_32x32.png"
cp "$PROJECT_ROOT/assets/app-icon-64.png" "$ICONSET_DIR/icon_32x32@2x.png"
cp "$PROJECT_ROOT/assets/app-icon-128.png" "$ICONSET_DIR/icon_128x128.png"
cp "$PROJECT_ROOT/assets/app-icon-256.png" "$ICONSET_DIR/icon_128x128@2x.png"
cp "$PROJECT_ROOT/assets/app-icon-256.png" "$ICONSET_DIR/icon_256x256.png"
cp "$PROJECT_ROOT/assets/app-icon-512.png" "$ICONSET_DIR/icon_256x256@2x.png"
cp "$PROJECT_ROOT/assets/app-icon-512.png" "$ICONSET_DIR/icon_512x512.png"

# Create 512@2x if we have it, otherwise duplicate 512
if [[ -f "$PROJECT_ROOT/assets/app-icon-1024.png" ]]; then
    cp "$PROJECT_ROOT/assets/app-icon-1024.png" "$ICONSET_DIR/icon_512x512@2x.png"
else
    cp "$PROJECT_ROOT/assets/app-icon-512.png" "$ICONSET_DIR/icon_512x512@2x.png"
fi

# Convert to icns
iconutil -c icns "$ICONSET_DIR" -o "$RESOURCES_DIR/AppIcon.icns"
rm -rf "$ICONSET_DIR"

# Create PkgInfo
echo "APPL????" > "$CONTENTS_DIR/PkgInfo"

ENTITLEMENTS="$PROJECT_ROOT/macos/entitlements.plist"
SIGN_IDENTITY="${MACOS_SIGN_IDENTITY:-}"

NOTARY_ARGS=()
if [[ -n "${APPLE_API_KEY_PATH:-}" && -n "${APPLE_API_KEY_ID:-}" && -n "${APPLE_API_ISSUER_ID:-}" ]]; then
    NOTARY_ARGS=(--key "$APPLE_API_KEY_PATH" --key-id "$APPLE_API_KEY_ID" --issuer "$APPLE_API_ISSUER_ID")
elif [[ -n "${MACOS_NOTARY_PROFILE:-}" ]]; then
    NOTARY_ARGS=(--keychain-profile "$MACOS_NOTARY_PROFILE")
fi

# Submit a file to Apple's notary service and wait. `notarytool submit --wait`
# can exit 0 on an Invalid verdict, so the status is read from its JSON and the
# log printed when it is not Accepted.
notarize() {
    local file="$1" result status id
    result="$(mktemp)"
    echo "    Submitting $(basename "$file") for notarization..."
    xcrun notarytool submit "$file" "${NOTARY_ARGS[@]}" --wait --output-format json > "$result"
    status="$(plutil -extract status raw -o - "$result" 2>/dev/null || echo unknown)"
    id="$(plutil -extract id raw -o - "$result" 2>/dev/null || echo "")"
    echo "    Notarization status: $status${id:+ (submission $id)}"
    if [[ "$status" != "Accepted" ]]; then
        cat "$result"
        [[ -n "$id" ]] && xcrun notarytool log "$id" "${NOTARY_ARGS[@]}" || true
        rm -f "$result"
        echo "Error: notarization of $file failed"
        exit 1
    fi
    rm -f "$result"
}

if [[ -n "$SIGN_IDENTITY" ]]; then
    echo "==> Signing with: $SIGN_IDENTITY"
    # Inside out: the nested daemon first, then the bundle (which signs the
    # main executable and seals everything else).
    SIGN_ARGS=(--force --timestamp --options runtime --entitlements "$ENTITLEMENTS" --sign "$SIGN_IDENTITY")
    codesign "${SIGN_ARGS[@]}" "$MACOS_DIR/okena-daemon"
    codesign "${SIGN_ARGS[@]}" "$MACOS_DIR/okena"
    codesign "${SIGN_ARGS[@]}" "$APP_BUNDLE"
    codesign --verify --strict --deep --verbose=2 "$APP_BUNDLE"

    if [[ ${#NOTARY_ARGS[@]} -gt 0 ]]; then
        echo "==> Notarizing app..."
        NOTARIZE_ZIP="$DIST_DIR/$APP_NAME-notarize.zip"
        rm -f "$NOTARIZE_ZIP"
        ditto -c -k --keepParent "$APP_BUNDLE" "$NOTARIZE_ZIP"
        notarize "$NOTARIZE_ZIP"
        rm -f "$NOTARIZE_ZIP"
        xcrun stapler staple "$APP_BUNDLE"
        spctl --assess --type execute --verbose=2 "$APP_BUNDLE"
    else
        echo "    No notarization credentials set: the app is signed but not notarized."
    fi
else
    echo "==> Ad-hoc code signing (set MACOS_SIGN_IDENTITY for a Developer ID build)..."
    codesign --force --sign - "$MACOS_DIR/okena-daemon"
    codesign --force --sign - "$MACOS_DIR/okena"
    codesign --force --sign - "$APP_BUNDLE"
fi

echo "==> App bundle created at: $APP_BUNDLE"

# Create DMG if requested
if [[ "$CREATE_DMG" == true ]]; then
    echo "==> Creating DMG..."
    DMG_NAME="Okena-$VERSION-$TARGET.dmg"
    DMG_PATH="$DIST_DIR/$DMG_NAME"

    # Remove existing DMG
    rm -f "$DMG_PATH"

    # Create temporary DMG directory
    DMG_TEMP="$DIST_DIR/dmg-temp"
    rm -rf "$DMG_TEMP"
    mkdir -p "$DMG_TEMP"

    # Copy app to temp directory
    cp -R "$APP_BUNDLE" "$DMG_TEMP/"

    # Create symlink to Applications
    ln -s /Applications "$DMG_TEMP/Applications"

    # Create DMG (retry up to 3 times — hdiutil can fail with "Resource busy" on CI)
    for attempt in 1 2 3; do
        if hdiutil create -volname "$APP_NAME" \
            -srcfolder "$DMG_TEMP" \
            -ov -format UDZO \
            "$DMG_PATH"; then
            break
        fi
        echo "    hdiutil failed (attempt $attempt/3), retrying in 5s..."
        sleep 5
        if [[ $attempt -eq 3 ]]; then
            echo "Error: hdiutil create failed after 3 attempts"
            exit 1
        fi
    done

    # Clean up
    rm -rf "$DMG_TEMP"

    if [[ -n "$SIGN_IDENTITY" ]]; then
        echo "==> Signing DMG..."
        codesign --force --timestamp --sign "$SIGN_IDENTITY" "$DMG_PATH"
        if [[ ${#NOTARY_ARGS[@]} -gt 0 ]]; then
            echo "==> Notarizing DMG..."
            notarize "$DMG_PATH"
            xcrun stapler staple "$DMG_PATH"
        fi
    fi

    echo "==> DMG created at: $DMG_PATH"
fi

echo "==> Done!"
echo ""
echo "To install, either:"
echo "  1. Drag '$APP_NAME.app' to /Applications"
echo "  2. Run: cp -R \"$APP_BUNDLE\" /Applications/"
