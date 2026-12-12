#!/bin/sh
# Install or update agentally on Ubuntu/Debian (x86-64) or macOS (Apple silicon):
#
#   gh api repos/jacob-huang/agentally/contents/install.sh -H 'Accept: application/vnd.github.raw' | sh
#
# or from a checkout: ./install.sh [--build]
#
#   --build          build this checkout instead of downloading a release
#   --version X.Y.Z  that release instead of the latest
# Everything else goes to `agentally setup`: --no-voice, --no-hooks, --no-gnome,
# --model NAME.
#
# Linux: installs the .deb with apt (asks for your password). macOS: puts
# Agentally.app in ~/Applications, no password. While the repository is private,
# downloading needs the GitHub CLI, logged in (`gh auth login`).
set -eu
repo=jacob-huang/agentally

die() { echo "agentally: $*" >&2; exit 1; }

# GitHub CLI, also where a bare PATH misses it.
find_gh() {
    for gh in "$(command -v gh || true)" /opt/homebrew/bin/gh /usr/local/bin/gh "$HOME/.local/bin/gh"; do
        [ -z "$gh" ] || [ ! -x "$gh" ] || return 0
    done
    gh=
    return 1
}

# download TAG DIR FILE...
download() {
    tag=$1 dir=$2
    shift 2
    for f in "$@"; do
        echo "downloading $f"
        if [ -n "$gh" ]; then
            "$gh" release download "$tag" -R "$repo" -p "$f" -D "$dir" || die "no $f in release $tag"
        else
            curl -fL --progress-bar -o "$dir/$f" "https://github.com/$repo/releases/download/$tag/$f" || die "no $f in release $tag"
        fi
    done
}

main() {
    build=0 version=
    setup=
    while [ $# -gt 0 ]; do
        case "$1" in
            --build) build=1 ;;
            --version) [ $# -ge 2 ] || die "--version needs a number"; version=${2#v}; shift ;;
            --no-voice|--no-hooks|--no-gnome) setup="$setup $1" ;;
            --model) [ $# -ge 2 ] || die "--model needs a name"; setup="$setup --model $2"; shift ;;
            -h|--help) sed -n '2,17p' "$0"; exit 0 ;;
            *) die "unknown option $1" ;;
        esac
        shift
    done
    [ "$(id -u)" -ne 0 ] || die "run as your own user, not root"
    os=$(uname -s)
    case "$os-$(uname -m)" in
        Darwin-arm64) ;;
        Linux-x86_64) command -v apt-get >/dev/null || die "needs a Debian or Ubuntu system; build from source on others (README)" ;;
        *) die "no package for $os on $(uname -m)" ;;
    esac
    command -v curl >/dev/null || die "needs curl: sudo apt install curl"

    tmp=$(mktemp -d)
    trap 'rm -rf "$tmp"' EXIT
    if [ "$build" = 1 ]; then
        cd "$(dirname "$0")"
        [ -f packaging/setup.sh ] || die "--build works only from a checkout"
        if [ "$os" = Darwin ]; then
            packaging/macos/build-app.sh
            cp -R target/macos/Agentally.app "$tmp/"
        else
            deb=$(packaging/debian/build-deb.sh | tail -1)
            cp "$deb" "$tmp/"
        fi
    else
        gh=
        if ! curl -fsS -m 20 -o /dev/null "https://api.github.com/repos/$repo" 2>/dev/null; then
            find_gh || die "the repository is private: install the GitHub CLI (Ubuntu: sudo apt install gh), run 'gh auth login', then try again"
            "$gh" api "repos/$repo" >/dev/null 2>&1 || die "no access to $repo: run '$gh auth login', then try again (on a Mac, in a terminal on its own desktop: over SSH the login is locked away)"
        fi
        if [ -z "$version" ]; then
            path="repos/$repo/releases/latest"
            json=$(if [ -n "$gh" ]; then "$gh" api "$path"; else curl -fsS "https://api.github.com/$path"; fi) || die "cannot read the latest release"
            version=$(printf '%s' "$json" | tr ',' '\n' | sed -n 's/.*"tag_name": *"v\([0-9.]*\)".*/\1/p' | head -1)
            [ -n "$version" ] || die "cannot read the latest release"
        fi
        if [ "$os" = Darwin ]; then file="agentally-$version-macos-arm64.tar.gz"; else file="agentally_${version}_amd64.deb"; fi
        download "v$version" "$tmp" "$file" SHA256SUMS
        (
            cd "$tmp"
            grep "  $file\$" SHA256SUMS > sum || die "$file is not in SHA256SUMS"
            if [ "$os" = Darwin ]; then shasum -a 256 -c sum; else sha256sum -c sum; fi
        ) || die "checksum mismatch; nothing installed"
        [ "$os" != Darwin ] || tar -xzf "$tmp/$file" -C "$tmp"
    fi

    if [ "$os" = Darwin ]; then
        "$tmp/Agentally.app/Contents/Resources/install-app.sh"
        agentally="$HOME/Applications/Agentally.app/Contents/MacOS/agentally"
    else
        chmod 755 "$tmp" # apt reads the file as another user
        rule=/etc/udev/rules.d/70-agentally.rules
        echo "installing the package (asks for your password)"
        # A rule from the old script install would override the package's.
        sudo sh -c "AGENTALLY_INSTALLER=1 apt-get install -qq -o Dpkg::Use-Pty=0 --reinstall --allow-downgrades '$tmp'/agentally_*.deb \
            && if [ -f $rule ]; then rm $rule && udevadm control --reload-rules; fi"
        agentally=/usr/bin/agentally
    fi
    # shellcheck disable=SC2086 # options, checked above
    "$agentally" setup $setup
    case ":$PATH:" in
        *":$(dirname "$agentally"):"*|*":$HOME/.local/bin:"*) ;;
        *) echo "note: add ~/.local/bin to your PATH to use the agentally command" ;;
    esac
}

# Called last, so a download that stops halfway runs nothing.
main "$@"
