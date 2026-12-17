#!/bin/sh
# Sign the Agentally.app this script is in, put it in ~/Applications and start
# it at login. Run by install.sh and `agentally update`; safe to run again.
#
# Signed with a self-signed certificate made on first use and kept in its own
# keychain (not your login keychain). macOS ties the Accessibility and
# Microphone permissions to that certificate, so they survive updates.
set -eu
[ "$(id -u)" -ne 0 ] || { echo "run as your own user, not root" >&2; exit 1; }
app=$(cd "$(dirname "$0")/../.." && pwd)
id=io.github.jacob-huang.agentally
dest="$HOME/Applications/Agentally.app"
[ "$app" != "$dest" ] || { echo "already installed at $dest" >&2; exit 1; }
logs="$HOME/Library/Logs/agentally"
agents="$HOME/Library/LaunchAgents"
domain="gui/$(id -u)"

# Before 0.3.0 this was Vibekey.app (io.github.jacob-huang.vibekey). Move its
# directories, keeping a link at each old path, and the signing keychain.
for d in "$HOME/Library/Application Support" "$HOME/Library/Logs" "$HOME/.config" "$HOME/.local/state" "$HOME/.local/share"; do
    if [ -d "$d/vibekey" ] && [ ! -L "$d/vibekey" ] && [ ! -e "$d/agentally" ]; then
        mv "$d/vibekey" "$d/agentally" && ln -s agentally "$d/vibekey"
    fi
done
# One install at a time: two at once (an update and a reinstall) leave the
# app's files and the running programs from different versions.
lock="$HOME/Library/Application Support/agentally/install.lock"
mkdir -p "$(dirname "$lock")"
if ! mkdir "$lock" 2>/dev/null; then
    pid=$(cat "$lock/pid" 2>/dev/null || true)
    if [ -n "$pid" ] && kill -0 "$pid" 2>/dev/null; then
        echo "another agentally install is running (process $pid); try again when it has finished" >&2
        exit 1
    fi
    # Left behind by an install that was killed.
    rm -rf "$lock"
    mkdir "$lock"
fi
echo $$ > "$lock/pid"
unlock() { rm -rf "$lock"; }
trap unlock EXIT
trap 'exit 1' HUP INT TERM
sign="$HOME/Library/Application Support/agentally/signing"
kc="$sign/agentally.keychain-db"
[ ! -f "$sign/vibekey.keychain-db" ] || [ -e "$kc" ] || mv "$sign/vibekey.keychain-db" "$kc"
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
            'CN=Agentally self-signed' '[v3]' 'basicConstraints=critical,CA:false' \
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
trap 'search; unlock' EXIT
search "$kc"
codesign --force --keychain "$kc" --sign "$cert" --identifier "$id.whisper" "$app/Contents/Helpers/whisper-server"
codesign --force --keychain "$kc" --sign "$cert" --identifier "$id.cli" "$app/Contents/MacOS/agentally"
codesign --force --keychain "$kc" --sign "$cert" --identifier "$id.menubar" "$app/Contents/MacOS/agentally-menubar"
codesign --force --keychain "$kc" --sign "$cert" --identifier "$id.siri-pair" "$app/Contents/MacOS/agentally-siri-pair"
codesign --force --keychain "$kc" --sign "$cert" --identifier "$id" "$app"
codesign --verify --strict "$app"
search
trap unlock EXIT

# Stop the running programs first; the daemon hands the keys and lights back.
stop() {
    launchctl print "$domain/$1" >/dev/null 2>&1 || return 0
    launchctl bootout "$domain/$1" || true
    # Until it has exited (launchd kills it after 20 s): a bootstrap while
    # it is still loaded fails with "5: Input/output error".
    for _ in $(seq 1 25); do
        launchctl print "$domain/$1" >/dev/null 2>&1 || break
        sleep 1
    done
}
stop "$id"
stop "$id-menubar"
stop "$id-whisper"
old=io.github.jacob-huang.vibekey
stop "$old"
stop "$old-whisper"
rm -f "$agents/$old.plist" "$agents/$old-whisper.plist"
rm -rf "$HOME/Applications/Vibekey.app"
mkdir -p "$HOME/Applications" "$logs" "$agents" "$HOME/.local/bin"
rm -rf "$dest.new" && cp -R "$app" "$dest.new"
rm -rf "$dest" && mv "$dest.new" "$dest"
sed -e "s#@APP@#$dest#" -e "s#@LOG@#$logs/agentallyd.log#" "$dest/Contents/Resources/agent.plist" > "$agents/$id.plist"
ln -sfn "$dest/Contents/MacOS/agentally" "$HOME/.local/bin/agentally"
# The command's name before 0.3.0, for hooks and scripts written then.
[ ! -L "$HOME/.local/bin/vibekey" ] || ln -sfn "$dest/Contents/MacOS/agentally" "$HOME/.local/bin/vibekey"
launchctl bootstrap "$domain" "$agents/$id.plist"
# The menu bar indicator: a mark per agent.
sed -e "s#@APP@#$dest#" -e "s#@LOG@#$logs/menubar.log#" "$dest/Contents/Resources/menubar.plist" > "$agents/$id-menubar.plist"
launchctl bootstrap "$domain" "$agents/$id-menubar.plist"
# Set up by `agentally setup`.
[ ! -f "$agents/$id-whisper.plist" ] || launchctl bootstrap "$domain" "$agents/$id-whisper.plist"
echo "installed $dest"
