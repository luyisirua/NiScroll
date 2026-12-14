#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT_DIR"

VERSION="$(awk -F'"' '/^version =/{print $2; exit}' Cargo.toml)"
ARCH="$(uname -m)"
if [ "$ARCH" = "arm64" ]; then
  ARTIFACT="NiScroll-macos-arm64"
else
  ARTIFACT="NiScroll-macos-x64"
fi

# 若存在 logo.png 且尚未生成或比 AppIcon.icns 更新，则自动转换为 .icns
if [ -f "logo.png" ] && { [ ! -f "resources/AppIcon.icns" ] || [ "logo.png" -nt "resources/AppIcon.icns" ]; }; then
  TMP_ICONSET="$(mktemp -d)/AppIcon.iconset"
  mkdir -p "$TMP_ICONSET"
  for sz in 16 32 128 256 512; do
    sips -z "$sz" "$sz" "logo.png" --out "$TMP_ICONSET/icon_${sz}x${sz}.png" >/dev/null
    sz2=$((sz * 2))
    sips -z "$sz2" "$sz2" "logo.png" --out "$TMP_ICONSET/icon_${sz}x${sz}@2x.png" >/dev/null
  done
  iconutil -c icns "$TMP_ICONSET" -o "resources/AppIcon.icns"
  rm -rf "$(dirname "$TMP_ICONSET")"
fi

cargo build --release

STAGE_DIR="$(mktemp -d)"
trap 'rm -rf "$STAGE_DIR"' EXIT

APP="$STAGE_DIR/NiScroll.app"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources" dist
cp "target/release/NiScroll" "$APP/Contents/MacOS/NiScroll"
chmod +x "$APP/Contents/MacOS/NiScroll"
cp "resources/AppIcon.icns" "$APP/Contents/Resources/AppIcon.icns"

cat > "$APP/Contents/Info.plist" << EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key>
  <string>NiScroll</string>
  <key>CFBundleDisplayName</key>
  <string>NiScroll</string>
  <key>CFBundleIdentifier</key>
  <string>com.niscroll.app</string>
  <key>CFBundleVersion</key>
  <string>${VERSION}</string>
  <key>CFBundleShortVersionString</key>
  <string>${VERSION}</string>
  <key>CFBundleExecutable</key>
  <string>NiScroll</string>
  <key>CFBundleIconFile</key>
  <string>AppIcon</string>
  <key>CFBundlePackageType</key>
  <string>APPL</string>
  <key>LSMinimumSystemVersion</key>
  <string>11.0</string>
  <key>LSUIElement</key>
  <true/>
  <key>NSHighResolutionCapable</key>
  <true/>
</dict>
</plist>
EOF

# 优先使用本地持久化代码签名证书（确保覆盖安装后 macOS 辅助功能权限自动继承）；找不到时回退 ad-hoc 签名
SIGN_ID="${CODESIGN_IDENTITY:-}"
if [ -z "$SIGN_ID" ]; then
  if security find-identity -v -p codesigning 2>/dev/null | grep -Fq '"NiScroll Local Sign"'; then
    SIGN_ID="NiScroll Local Sign"
  else
    SIGN_ID="-"
  fi
fi

echo "Code signing with identity: $SIGN_ID"
codesign --force --deep --sign "$SIGN_ID" "$APP"
codesign --verify --deep --strict "$APP"

rm -rf "dist/NiScroll.app"
cp -R "$APP" "dist/NiScroll.app"

ln -s /Applications "$STAGE_DIR/Applications"
hdiutil create -volname "NiScroll" -srcfolder "$STAGE_DIR" -ov -format UDZO "dist/${ARTIFACT}.dmg"

echo "Built: $ROOT_DIR/dist/NiScroll.app"
echo "Built: $ROOT_DIR/dist/${ARTIFACT}.dmg"
