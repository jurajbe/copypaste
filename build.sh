#!/bin/bash
# Builds CopyPaste.app into dist/. With --install, also puts it in
# /Applications and starts it.
set -euo pipefail
cd "$(dirname "$0")"

if [[ "$(uname)" != Darwin ]]; then
    echo "This needs to run on a Mac." >&2
    exit 1
fi
if ! command -v cargo >/dev/null; then
    echo "Rust is missing. Install it from https://rustup.rs and try again." >&2
    exit 1
fi

export MACOSX_DEPLOYMENT_TARGET=13.0
cargo build --release --locked

app=dist/CopyPaste.app
rm -rf "$app"
mkdir -p "$app/Contents/MacOS"
cp Info.plist "$app/Contents/"
cp "${CARGO_TARGET_DIR:-target}/release/copypaste" "$app/Contents/MacOS/"
# "-" signs for this Mac only. macOS then asks for the Accessibility permission
# again after each rebuild; set CODESIGN_IDENTITY to a certificate to avoid that.
codesign --force --sign "${CODESIGN_IDENTITY:--}" "$app"
echo "Built $app"

if [[ "${1:-}" == --install ]]; then
    pkill -x copypaste || true
    rm -rf /Applications/CopyPaste.app
    cp -R "$app" /Applications/
    open /Applications/CopyPaste.app
    echo "Installed and started. Look for the clipboard icon in the menu bar."
fi
