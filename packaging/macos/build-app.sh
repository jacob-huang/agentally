#!/bin/sh
# Build Agentally.app from this checkout, not yet signed:
#   packaging/macos/build-app.sh      -> target/macos/Agentally.app
# Its Contents/Resources/install-app.sh signs and installs it.
set -eu
cd "$(dirname "$0")/../.."
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
command -v cargo >/dev/null || PATH="$HOME/.cargo/bin:$PATH"
whisper=$(packaging/build-whisper.sh)
export MACOSX_DEPLOYMENT_TARGET=13.3
# The linker in the Command Line Tools for macOS 27 (ld-27106) writes
# libraries with chained fixups, the default from macOS 12 on, that dyld
# refuses to load ("mis-aligned LINKEDIT string pool"); Rust's compile-time
# plugins are such libraries, so the build stops. Older linkers take the
# option too.
export RUSTFLAGS="${RUSTFLAGS:-} -C link-arg=-Wl,-no_fixup_chains"
cargo build --release --locked -p agentallyd -p agentally -p agentally-menubar

app=target/macos/Agentally.app
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Helpers" "$app/Contents/Resources"
cp target/release/agentallyd target/release/agentally target/release/agentally-menubar "$app/Contents/MacOS/"
# The Siri Remote's pairing helper (CoreBluetooth), with its own Info.plist
# embedded for the Bluetooth permission.
swiftc -O -target "$(uname -m)-apple-macos$MACOSX_DEPLOYMENT_TARGET" \
    -o "$app/Contents/MacOS/agentally-siri-pair" packaging/macos/agentally-siri-pair.swift \
    -Xlinker -sectcreate -Xlinker __TEXT -Xlinker __info_plist -Xlinker packaging/macos/agentally-siri-pair.plist
cp "$whisper/whisper-server" "$app/Contents/Helpers/"
sed "s/@VERSION@/$version/" packaging/macos/Info.plist > "$app/Contents/Info.plist"
# Licences of the Rust crates compiled in.
python3 packaging/rust-licenses.py "$app/Contents/Resources/RUST-DEPENDENCIES.txt" \
    "$(rustc -vV | sed -n 's/^host: //p')" agentallyd agentally agentally-menubar
cp LICENSE THIRD_PARTY_NOTICES.md "$whisper/LICENSE.whisper.cpp" packaging/setup.sh packaging/check.sh packaging/uninstall.sh \
    packaging/macos/install-app.sh packaging/macos/agent.plist packaging/macos/menubar.plist packaging/macos/whisper.plist "$app/Contents/Resources/"
echo "$PWD/$app"
