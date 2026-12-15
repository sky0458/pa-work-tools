#!/bin/bash
set -euo pipefail
binary=target/release/pa-work-tools
"$binary" --check-package
app="PA Work Tools.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources" work.iconset dist
cp "$binary" "$app/Contents/MacOS/pa-work-tools"
for n in 16 32 128 256; do
  sips -z "$n" "$n" icons/icon.png --out "work.iconset/icon_${n}x${n}.png" >/dev/null
done
for n in 16 128; do
  double=$((2*n))
  cp "work.iconset/icon_${double}x${double}.png" "work.iconset/icon_${n}x${n}@2x.png"
done
sips -z 64 64 icons/icon.png --out work.iconset/icon_32x32@2x.png >/dev/null
iconutil -c icns work.iconset -o "$app/Contents/Resources/AppIcon.icns"
cat > "$app/Contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleExecutable</key><string>pa-work-tools</string>
<key>CFBundleName</key><string>PA Work Tools</string>
<key>CFBundleDisplayName</key><string>PA Work Tools</string>
<key>CFBundleIdentifier</key><string>io.github.sky0458.pa-work-tools</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleIconFile</key><string>AppIcon</string>
<key>CFBundleShortVersionString</key><string>0.1.0</string>
<key>CFBundleVersion</key><string>1</string>
<key>NSHighResolutionCapable</key><true/>
<key>LSMinimumSystemVersion</key><string>12.0</string>
</dict></plist>
PLIST
plutil -lint "$app/Contents/Info.plist"
codesign --force --sign - --timestamp=none "$app"
codesign --verify --strict --verbose=2 "$app"
"$app/Contents/MacOS/pa-work-tools" --check-package
ditto -c -k --keepParent "$app" dist/pa-work-tools-macos.zip
cp README.md docs/*.txt docs/*.md Cargo.lock dist/
(cd dist && shasum -a 256 *.zip > SHA256SUMS)
