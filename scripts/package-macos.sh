#!/bin/bash
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
VERSION="$(awk -F '"' '/^version = / { print $2; exit }' "$REPO_ROOT/Cargo.toml")"
PACKAGE_VERSION="${VERSION%%[-+]*}"
PACKAGE_WORK_DIR="$(mktemp -d "${TMPDIR:-/tmp}/velora-package.XXXXXX")"
OUTPUT_DIR="${VELORA_PACKAGE_OUTPUT_DIR:-$REPO_ROOT/dist}"
APP_BUNDLE="$PACKAGE_WORK_DIR/payload/velora.app"
ICONSET_DIR="$PACKAGE_WORK_DIR/velora.iconset"

cleanup() {
    rm -rf "$PACKAGE_WORK_DIR"
}
trap cleanup EXIT

mkdir -p "$APP_BUNDLE/Contents/MacOS" "$APP_BUNDLE/Contents/Resources" \
    "$ICONSET_DIR" "$OUTPUT_DIR"

cargo build --manifest-path "$REPO_ROOT/Cargo.toml" --release --locked
cp "${CARGO_TARGET_DIR:-$REPO_ROOT/target}/release/velora" "$APP_BUNDLE/Contents/MacOS/velora"
cp "$REPO_ROOT/resources/macos/Info.plist" "$APP_BUNDLE/Contents/Info.plist"

/usr/libexec/PlistBuddy -c "Set :CFBundleShortVersionString $PACKAGE_VERSION" \
    "$APP_BUNDLE/Contents/Info.plist"
/usr/libexec/PlistBuddy -c "Set :CFBundleVersion $PACKAGE_VERSION" \
    "$APP_BUNDLE/Contents/Info.plist"
/usr/libexec/PlistBuddy -c "Set :CFBundleIconFile velora" \
    "$APP_BUNDLE/Contents/Info.plist"

render_icon() {
    pixel_size="$1"
    output_name="$2"
    # 小图的三条横线已对齐像素，直接缩放大图会让它们发虚。
    if [[ "$pixel_size" == 16 || "$pixel_size" == 32 ]]; then
        cp "$REPO_ROOT/assets/icon/velora-$pixel_size.png" "$ICONSET_DIR/$output_name"
        return
    fi
    sips -s format png -z "$pixel_size" "$pixel_size" \
        "$REPO_ROOT/assets/icon/velora.png" \
        --out "$ICONSET_DIR/$output_name" >/dev/null
}

render_icon 16 icon_16x16.png
render_icon 32 icon_16x16@2x.png
render_icon 32 icon_32x32.png
render_icon 64 icon_32x32@2x.png
render_icon 128 icon_128x128.png
render_icon 256 icon_128x128@2x.png
render_icon 256 icon_256x256.png
render_icon 512 icon_256x256@2x.png
render_icon 512 icon_512x512.png
render_icon 1024 icon_512x512@2x.png
iconutil -c icns "$ICONSET_DIR" -o "$APP_BUNDLE/Contents/Resources/velora.icns"

python3 "$REPO_ROOT/scripts/package-provenance.py" prepare "$APP_BUNDLE/Contents/Resources" \
    "$APP_BUNDLE/Contents/MacOS/velora"

plutil -lint "$APP_BUNDLE/Contents/Info.plist"
test -x "$APP_BUNDLE/Contents/MacOS/velora"

APP_OUTPUT="$OUTPUT_DIR/velora.app"
PKG_OUTPUT="$OUTPUT_DIR/velora-$VERSION.pkg"
DMG_OUTPUT="$OUTPUT_DIR/velora-$VERSION.dmg"
rm -rf "$APP_OUTPUT"
rm -f "$PKG_OUTPUT"
ditto "$APP_BUNDLE" "$APP_OUTPUT"

pkgbuild \
    --root "$PACKAGE_WORK_DIR/payload" \
    --identifier app.velora.editor \
    --version "$PACKAGE_VERSION" \
    --install-location /Applications \
    "$PACKAGE_WORK_DIR/velora-component.pkg"

sed "s/__VELORA_VERSION__/$PACKAGE_VERSION/g" \
    "$REPO_ROOT/resources/macos/pkg/Distribution.xml" \
    > "$PACKAGE_WORK_DIR/Distribution.xml"
productbuild \
    --distribution "$PACKAGE_WORK_DIR/Distribution.xml" \
    --package-path "$PACKAGE_WORK_DIR" \
    "$PKG_OUTPUT"

pkgutil --expand-full "$PKG_OUTPUT" "$PACKAGE_WORK_DIR/expanded-package"
test -f "$PACKAGE_WORK_DIR/expanded-package/velora-component.pkg/Payload/velora.app/Contents/Info.plist"

# 拖拽入口只放进磁盘镜像，不能进入安装到 /Applications 的 PKG 载荷。
ln -s /Applications "$PACKAGE_WORK_DIR/payload/Applications"
hdiutil create -ov -fs HFS+ -format UDZO -volname Velora \
    -srcfolder "$PACKAGE_WORK_DIR/payload" "$DMG_OUTPUT"
hdiutil verify "$DMG_OUTPUT"

echo "已生成：$APP_OUTPUT"
echo "已生成：$PKG_OUTPUT"
echo "已生成：$DMG_OUTPUT"
