#!/bin/sh
# Build and sign Vibekey.app from this checkout:
#   packaging/macos/build-app.sh      -> target/macos/Vibekey.app
#
# Signed with a self-signed certificate made on first use and kept in its own
# keychain (not your login keychain). macOS ties the Accessibility and
# Microphone permissions to that certificate, so they survive rebuilds.
set -eu
cd "$(dirname "$0")/../.."
id=io.github.jacob-huang.vibekey
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
command -v cargo >/dev/null || PATH="$HOME/.cargo/bin:$PATH"
cargo build --release --locked -p vibekeyd -p vibekey

app=target/macos/Vibekey.app
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp target/release/vibekeyd target/release/vibekey "$app/Contents/MacOS/"
sed "s/@VERSION@/$version/" packaging/macos/Info.plist > "$app/Contents/Info.plist"
cp LICENSE THIRD_PARTY_NOTICES.md "$app/Contents/Resources/"

sign="$HOME/Library/Application Support/vibekey/signing"
kc="$sign/vibekey.keychain-db"
if [ ! -f "$sign/sha1" ]; then
    echo "creating a signing certificate in $sign"
    rm -rf "$sign"
    (
        umask 077
        mkdir -p "$sign"
        openssl rand -hex 24 > "$sign/password"
        tmp=$(mktemp -d)
        trap 'rm -rf "$tmp"' EXIT
        printf '%s\n' '[req]' 'distinguished_name=dn' 'x509_extensions=v3' 'prompt=no' '[dn]' \
            'CN=Vibekey self-signed' '[v3]' 'basicConstraints=critical,CA:false' \
            'keyUsage=critical,digitalSignature' 'extendedKeyUsage=critical,codeSigning' > "$tmp/cnf"
        /usr/bin/openssl req -x509 -newkey rsa:2048 -nodes -keyout "$tmp/key" -out "$tmp/cert" -days 7300 -config "$tmp/cnf" 2>/dev/null
        /usr/bin/openssl pkcs12 -export -inkey "$tmp/key" -in "$tmp/cert" -out "$tmp/id.p12" -passout "file:$sign/password"
        pw=$(cat "$sign/password")
        security create-keychain -p "$pw" "$kc"
        security unlock-keychain -p "$pw" "$kc"
        security import "$tmp/id.p12" -k "$kc" -P "$pw" -T /usr/bin/codesign >/dev/null
        security set-key-partition-list -S apple-tool:,apple: -s -k "$pw" "$kc" >/dev/null 2>&1
        /usr/bin/openssl x509 -in "$tmp/cert" -noout -fingerprint -sha1 | sed 's/.*=//; s/://g' > "$sign/sha1"
    )
fi
security unlock-keychain -p "$(cat "$sign/password")" "$kc"
cert=$(cat "$sign/sha1")
codesign --force --keychain "$kc" --sign "$cert" --identifier "$id.cli" "$app/Contents/MacOS/vibekey"
codesign --force --keychain "$kc" --sign "$cert" --identifier "$id" "$app"
codesign --verify --strict "$app"
echo "$app"
