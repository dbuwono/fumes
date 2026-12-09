#!/bin/sh
set -eu

cd "$(dirname "$0")/.."
export CARGO_HOME="$PWD/.cargo-home"

version=$(awk -F '"' '
    /^\[package\]$/ { package = 1; next }
    /^\[/ { package = 0 }
    package && /^version[[:space:]]*=/ { print $2; exit }
' Cargo.toml)
if [ -z "$version" ]; then
    echo "Could not find the package version in Cargo.toml" >&2
    exit 1
fi

cargo build --release --locked --target-dir target

bundle=target/fumes.app
mkdir -p "$bundle/Contents/MacOS" "$bundle/Contents/Resources"
install -m 644 assets/fumes.icns "$bundle/Contents/Resources/fumes.icns"
install -m 755 target/release/fumes "$bundle/Contents/MacOS/fumes"
cat > "$bundle/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "https://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleExecutable</key>
    <string>fumes</string>
    <key>CFBundleIdentifier</key>
    <string>io.github.dicky-27.fumes</string>
    <key>CFBundleIconFile</key>
    <string>fumes</string>
    <key>CFBundleName</key>
    <string>fumes</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleShortVersionString</key>
    <string>$version</string>
    <key>CFBundleVersion</key>
    <string>$version</string>
    <key>LSMinimumSystemVersion</key>
    <string>13.0</string>
    <key>LSUIElement</key>
    <true/>
</dict>
</plist>
EOF
codesign --force --sign - "$bundle"

if [ "${1:-}" = "--install" ]; then
    pkill -x fumes || true
    rm -rf /Applications/fumes.app
    cp -R "$bundle" /Applications/
    open /Applications/fumes.app
fi
