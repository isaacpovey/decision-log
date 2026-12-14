#!/bin/sh
set -eu
cd "$(dirname "$0")"
cargo build --locked --release
app='target/release/Decision Log.app'
mkdir -p "$app/Contents/MacOS"
# Keep the previous executable mapped if the app is running during an upgrade.
binary="$app/Contents/MacOS/decision-log"
cp target/release/decision-log "$binary.new"
mv -f "$binary.new" "$binary"
cat > "$app/Contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleIdentifier</key><string>com.isaacpovey.decision-log</string>
    <key>CFBundleName</key><string>Decision Log</string>
    <key>CFBundleExecutable</key><string>decision-log</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
PLIST
codesign --force --sign - "$app"
