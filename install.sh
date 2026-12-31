#!/bin/sh
set -eu

fail() { echo "ccr: $*" >&2; exit 1; }
fetch() { curl -qfsSL --proto '=https' --connect-timeout 5 --max-time 60 --retry 2 "$@"; }

install_ccr() {
    releases=https://github.com/jonasrohw/ccr/releases
    dest=${1:-"${CCR_INSTALL_DIR:-$HOME/.local/bin}/ccr"}
    current=${2:-}
    dir=$(dirname "$dest")
    case "$(uname -s)" in
        Darwin) os=macos ;;
        Linux) os=linux ;;
        *) fail "unsupported operating system" ;;
    esac
    case "$(uname -m)" in
        arm64|aarch64) arch=arm64 ;;
        x86_64) arch=x86_64 ;;
        *) fail "unsupported architecture" ;;
    esac

    # Read the redirect without downloading the release page on every launch.
    url=$(curl -qfsSI --proto '=https' --max-time 5 -o /dev/null -w '%{redirect_url}' "$releases/latest")
    tag=${url##*/}
    [ "$url" = "$releases/tag/$tag" ] || fail "unexpected release URL"
    case "$tag" in *[!v0-9.]*) fail "invalid release tag" ;; esac
    echo "$tag" | grep -Eq '^v[0-9]+\.[0-9]+\.[0-9]+$' || fail "invalid release tag"
    if [ -n "$current" ]; then
        newest=$(printf '%s\n' "$current" "${tag#v}" | sort -t. -k1,1n -k2,2n -k3,3n | tail -1)
        if [ "$newest" = "$current" ]; then
            echo "ccr $current is up to date"
            return
        fi
    elif [ -e "$dest" ] || [ -L "$dest" ]; then
        fail "$dest already exists. Run ccr update or move it aside."
    fi

    mkdir -p "$dir"
    tmp=$(mktemp -d "$dir/.ccr.XXXXXXXX")
    trap 'rm -rf "$tmp"' EXIT
    trap 'exit 1' HUP INT TERM
    asset=ccr-$os-$arch
    base=$releases/download/$tag
    fetch -o "$tmp/ccr" "$base/$asset"
    fetch -o "$tmp/SHA256SUMS" "$base/SHA256SUMS"
    expected=$(awk -v file="$asset" '$2 == file { print $1 }' "$tmp/SHA256SUMS")
    if command -v sha256sum >/dev/null 2>&1; then
        actual=$(sha256sum < "$tmp/ccr")
    else
        actual=$(shasum -a 256 < "$tmp/ccr")
    fi
    [ -n "$expected" ] && [ "${actual%% *}" = "$expected" ] || fail "checksum mismatch for $asset"
    chmod 755 "$tmp/ccr"
    [ "$("$tmp/ccr" --version)" = "ccr ${tag#v}" ] || fail "unexpected binary version"
    if [ -n "$current" ]; then
        [ "$("$dest" --version)" = "ccr $current" ] || fail "installed version changed during update"
    fi
    mv -f "$tmp/ccr" "$dest"
    echo "Installed ccr ${tag#v} at $dest"
    case ":${PATH}:" in
        *":$dir:"*) ;;
        *) echo "Add $dir to your PATH to run ccr." ;;
    esac
}

install_ccr "$@"
