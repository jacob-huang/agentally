#!/bin/sh
# Sign the Vibekey.app this script is in, put it in ~/Applications and start
# it at login. Run by install.sh and `vibekey update`; safe to run again.
#
# Signed with a self-signed certificate made on first use and kept in its own
# keychain (not your login keychain). macOS ties the Accessibility and
# Microphone permissions to that certificate, so they survive updates.
set -eu
[ "$(id -u)" -ne 0 ] || { echo "run as your own user, not root" >&2; exit 1; }
app=$(cd "$(dirname "$0")/../.." && pwd)
id=io.github.jacob-huang.vibekey
dest="$HOME/Applications/Vibekey.app"
[ "$app" != "$dest" ] || { echo "already installed at $dest" >&2; exit 1; }
logs="$HOME/Library/Logs/vibekey"
agents="$HOME/Library/LaunchAgents"
domain="gui/$(id -u)"

sign="$HOME/Library/Application Support/vibekey/signing"
kc="$sign/vibekey.keychain-db"
if [ ! -f "$sign/sha1" ]; then
    echo "creating a signing certificate in $sign"
    rm -rf "$sign"
    (
        umask 077
        mkdir -p "$sign"
        /usr/bin/openssl rand -hex 24 > "$sign/password"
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
# Before macOS 27, codesign only finds certificates in keychains on the user's
# search list, whatever --keychain says. Put ours there while signing.
searched=$(security list-keychains -d user | sed 's/^ *"//; s/"$//' | grep -vxF "$kc" || true)
search() (
    IFS='
'
    set -f
    # shellcheck disable=SC2086 # one keychain per line
    security list-keychains -d user -s "$@" $searched
)
trap search EXIT
trap 'exit 1' HUP INT TERM
search "$kc"
codesign --force --keychain "$kc" --sign "$cert" --identifier "$id.whisper" "$app/Contents/Helpers/whisper-server"
codesign --force --keychain "$kc" --sign "$cert" --identifier "$id.cli" "$app/Contents/MacOS/vibekey"
codesign --force --keychain "$kc" --sign "$cert" --identifier "$id" "$app"
codesign --verify --strict "$app"
search
trap - EXIT HUP INT TERM

# Stop the running programs first; the daemon hands the keys and lights back.
stop() {
    launchctl print "$domain/$1" >/dev/null 2>&1 || return 0
    launchctl bootout "$domain/$1" || true
    for _ in 1 2 3 4 5 6 7 8 9 10; do
        launchctl print "$domain/$1" >/dev/null 2>&1 || break
        sleep 1
    done
}
stop "$id"
stop "$id-whisper"
mkdir -p "$HOME/Applications" "$logs" "$agents" "$HOME/.local/bin"
rm -rf "$dest.new" && cp -R "$app" "$dest.new"
rm -rf "$dest" && mv "$dest.new" "$dest"
sed -e "s#@APP@#$dest#" -e "s#@LOG@#$logs/vibekeyd.log#" "$dest/Contents/Resources/agent.plist" > "$agents/$id.plist"
ln -sfn "$dest/Contents/MacOS/vibekey" "$HOME/.local/bin/vibekey"
launchctl bootstrap "$domain" "$agents/$id.plist"
# Set up by `vibekey setup`.
[ ! -f "$agents/$id-whisper.plist" ] || launchctl bootstrap "$domain" "$agents/$id-whisper.plist"
echo "installed $dest"
