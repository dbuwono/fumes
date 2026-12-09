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

# UNIVERSAL=1 builds one binary for Apple silicon and Intel.
if [ "${UNIVERSAL:-0}" = 1 ]; then
    cargo build --release --locked --target-dir target --target aarch64-apple-darwin
    cargo build --release --locked --target-dir target --target x86_64-apple-darwin
    mkdir -p target/release
    lipo -create -output target/release/fumes \
        target/aarch64-apple-darwin/release/fumes target/x86_64-apple-darwin/release/fumes
else
    cargo build --release --locked --target-dir target
fi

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
# SIGN_IDENTITY names a Developer ID certificate for a release; the default is an ad-hoc signature.
identity=${SIGN_IDENTITY:--}
if [ "$identity" = - ]; then
    codesign --force --sign - "$bundle"
else
    codesign --force --options runtime --timestamp --sign "$identity" "$bundle"
fi

if [ "${1:-}" = "--install" ]; then
    pkill -x fumes || true
    rm -rf /Applications/fumes.app
    cp -R "$bundle" /Applications/
    open /Applications/fumes.app
fi
