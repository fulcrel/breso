#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
APP_NAME="Breso"
BUNDLE_ID="dev.breso.desktop"
VERSION="$(awk -F'"' '/^version = / { print $2; exit }' "$ROOT_DIR/Cargo.toml")"
TARGET_TRIPLE="${1:-}"

if [[ -n "$TARGET_TRIPLE" ]]; then
  echo "[Breso] Building release binary for target: $TARGET_TRIPLE"
  cargo build --release --manifest-path "$ROOT_DIR/Cargo.toml" --target "$TARGET_TRIPLE"
  BIN_PATH="$ROOT_DIR/target/$TARGET_TRIPLE/release/$APP_NAME"
  ARCH_LABEL="${TARGET_TRIPLE%%-*}"
  OUT_DIR="$ROOT_DIR/target/$TARGET_TRIPLE/release/bundle"
else
  echo "[Breso] Building native release binary..."
  cargo build --release --manifest-path "$ROOT_DIR/Cargo.toml"
  BIN_PATH="$ROOT_DIR/target/release/$APP_NAME"
  RAW_ARCH="$(uname -m)"
  if [[ "$RAW_ARCH" == "arm64" ]]; then
    ARCH_LABEL="aarch64"
  else
    ARCH_LABEL="$RAW_ARCH"
  fi
  OUT_DIR="$ROOT_DIR/target/release/bundle"
fi

APP_BUNDLE="$OUT_DIR/$APP_NAME.app"
DMG_STAGING="$OUT_DIR/dmg-staging"
DMG_PATH="$OUT_DIR/${APP_NAME}_${VERSION}_${ARCH_LABEL}.dmg"

rm -rf "$APP_BUNDLE" "$DMG_STAGING" "$DMG_PATH"
mkdir -p "$APP_BUNDLE/Contents/MacOS" "$APP_BUNDLE/Contents/Resources" "$DMG_STAGING"

cp "$BIN_PATH" "$APP_BUNDLE/Contents/MacOS/$APP_NAME"
chmod +x "$APP_BUNDLE/Contents/MacOS/$APP_NAME"
cp "$ROOT_DIR/assets/icons/icon.icns" "$APP_BUNDLE/Contents/Resources/icon.icns"

cat > "$APP_BUNDLE/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleDevelopmentRegion</key>
  <string>en</string>
  <key>CFBundleDisplayName</key>
  <string>${APP_NAME}</string>
  <key>CFBundleExecutable</key>
  <string>${APP_NAME}</string>
  <key>CFBundleIconFile</key>
  <string>icon.icns</string>
  <key>CFBundleIdentifier</key>
  <string>${BUNDLE_ID}</string>
  <key>CFBundleInfoDictionaryVersion</key>
  <string>6.0</string>
  <key>CFBundleName</key>
  <string>${APP_NAME}</string>
  <key>CFBundlePackageType</key>
  <string>APPL</string>
  <key>CFBundleShortVersionString</key>
  <string>${VERSION}</string>
  <key>CFBundleVersion</key>
  <string>${VERSION}</string>
  <key>LSMinimumSystemVersion</key>
  <string>11.0</string>
  <key>NSHighResolutionCapable</key>
  <true/>
  <key>NSSupportsAutomaticGraphicsSwitching</key>
  <true/>
</dict>
</plist>
EOF

# Ad-hoc sign so macOS allows clean local execution
codesign --force --deep --sign - "$APP_BUNDLE" >/dev/null 2>&1 || true

cp -R "$APP_BUNDLE" "$DMG_STAGING/"
cp "$ROOT_DIR/LICENSE" "$DMG_STAGING/LICENSE"
cp "$ROOT_DIR/THIRD_PARTY_NOTICES.md" "$DMG_STAGING/THIRD_PARTY_NOTICES.md"
ln -s /Applications "$DMG_STAGING/Applications"

hdiutil create \
  -volname "$APP_NAME" \
  -srcfolder "$DMG_STAGING" \
  -ov \
  -format UDZO \
  "$DMG_PATH" >/dev/null

rm -rf "$DMG_STAGING"

echo "[Breso] Built app bundle: $APP_BUNDLE"
echo "[Breso] Built installer DMG: $DMG_PATH"
ls -lh "$BIN_PATH" "$DMG_PATH"
