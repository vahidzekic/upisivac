#!/bin/bash
# Pravi dist/Upisivač.app (univerzalni: Apple Silicon + Intel) i dist/Upisivac-macOS.zip
#   bash scripts/build-mac.sh          (univerzalni)
#   bash scripts/build-mac.sh native   (samo za ovaj Mac, brže)
set -euo pipefail
cd "$(dirname "$0")/.."
VER=$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)
APP="dist/Upisivač.app"
if [[ "${1:-}" == native ]]; then
  cargo build --release
  BIN=target/release/upisivac
else
  rustup target add aarch64-apple-darwin x86_64-apple-darwin >/dev/null
  cargo build --release --target aarch64-apple-darwin
  cargo build --release --target x86_64-apple-darwin
  mkdir -p target/universal
  lipo -create -output target/universal/upisivac \
    target/aarch64-apple-darwin/release/upisivac target/x86_64-apple-darwin/release/upisivac
  BIN=target/universal/upisivac
fi
rm -rf "$APP"; mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$BIN" "$APP/Contents/MacOS/upisivac"
cp assets/icon.icns "$APP/Contents/Resources/icon.icns"
cat > "$APP/Contents/Info.plist" <<PL
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleName</key><string>Upisivač</string>
<key>CFBundleDisplayName</key><string>Upisivač</string>
<key>CFBundleIdentifier</key><string>io.github.vahidzekic.upisivac</string>
<key>CFBundleExecutable</key><string>upisivac</string>
<key>CFBundleIconFile</key><string>icon</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleShortVersionString</key><string>$VER</string>
<key>CFBundleVersion</key><string>$VER</string>
<key>LSMinimumSystemVersion</key><string>11.0</string>
<key>NSHighResolutionCapable</key><true/>
<key>LSApplicationCategoryType</key><string>public.app-category.utilities</string>
</dict></plist>
PL
xattr -cr "$APP" 2>/dev/null || true
codesign --force --sign - "$APP/Contents/MacOS/upisivac"
codesign --force --sign - "$APP"
codesign --verify --strict "$APP"
rm -f dist/Upisivac-macOS.zip
(cd dist && ditto -c -k --keepParent "Upisivač.app" Upisivac-macOS.zip)
lipo -info "$APP/Contents/MacOS/upisivac"
ls -la dist
