#!/bin/sh
set -eu

# Simulate GitHub Releases without touching the actual installation or network.
root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT
export PATH="$root:$PATH" CCR_INSTALL_DIR="$root/bin with spaces"
export FIXTURE="$root" VERSION=99.0.0 HOME="$root/home" CCR_INDEX_FILE="$root/index.db"
export CCR_CLAUDE_DIR="$root/claude" CCR_CODEX_DIR="$root/codex" CCR_GEMINI_DIR="$root/gemini"
export CCR_OPENCODE_DIR="$root/opencode" CCR_ANTIGRAVITY_DIR="$root/antigravity"
unset CCR_NO_AUTO_UPDATE
cat > "$root/curl" <<'STUB'
#!/bin/sh
set -eu
while [ "$1" != -o ]; do shift; done
case "$2" in
    /dev/null)
        echo "$VERSION" >> "$FIXTURE/checks"
        [ "$VERSION" != offline ] || exit 7
        echo "https://github.com/jonasrohw/ccr/releases/tag/v$VERSION" ;;
    */SHA256SUMS) cp "$FIXTURE/sums" "$2" ;;
    */ccr)
        if [ -n "${WAIT_FOR_CLI:-}" ]; then
            n=0
            while [ ! -e "$FIXTURE/continue" ]; do
                n=$((n + 1)); [ "$n" -lt 250 ] || exit 1
                sleep 0.02
            done
        fi
        cp "$FIXTURE/binary" "$2"; echo "${3##*/}" > "$FIXTURE/asset" ;;
    *) exit 1 ;;
esac
STUB
chmod +x "$root/curl"
printf '#!/bin/sh\necho "ccr 99.0.0"\n' > "$root/binary"
case "$(uname -s)" in Darwin) os=macos ;; Linux) os=linux ;; esac
case "$(uname -m)" in arm64|aarch64) arch=arm64 ;; x86_64) arch=x86_64 ;; esac
asset=ccr-$os-$arch
hash=$(shasum -a 256 < "$root/binary")
echo "${hash%% *}  $asset" > "$root/sums"
sh install.sh
test "$(cat "$root/asset")" = "$asset"
test "$("$CCR_INSTALL_DIR/ccr" --version)" = "ccr 99.0.0"

cp "$1" "$root/installed"
version=$("$root/installed" --version)
VERSION="${version#ccr }" "$root/installed" update
VERSION=0.0.1 "$root/installed" update
if VERSION=99.0.0-rc "$root/installed" update; then exit 1; fi
cmp "$root/installed" "$1"
echo broken >> "$root/binary"
if "$root/installed" update; then exit 1; fi
cmp "$root/installed" "$1"
printf '#!/bin/sh\necho "ccr 99.0.0"\n' > "$root/binary"
if VERSION=99.0.1 "$root/installed" update; then exit 1; fi
cmp "$root/installed" "$1"
"$root/installed" update
cmp "$root/installed" "$root/binary"

wait_for() {
    n=0
    until "$@"; do
        n=$((n + 1)); [ "$n" -lt 250 ] || exit 1
        sleep 0.02
    done
}

cp "$1" "$root/installed"
: > "$root/checks"
"$root/installed" --help >/dev/null
CCR_NO_AUTO_UPDATE=1 "$root/installed" stats > "$root/expected"
# Even an empty picker that exits immediately should start a check.
VERSION=offline "$root/installed" 2>"$root/error" && exit 1
grep -q 'no sessions found' "$root/error"
wait_for grep -qx offline "$root/checks"
cmp "$root/installed" "$1"

# A slow download must neither block a pipeline nor change its output.
WAIT_FOR_CLI=1 "$root/installed" stats > "$root/out" 2> "$root/err"
cmp "$root/expected" "$root/out"
test ! -s "$root/err"
cmp "$root/installed" "$1"
touch "$root/continue"
wait_for cmp -s "$root/installed" "$root/binary"
test "$(cat "$root/checks")" = "$(printf 'offline\n99.0.0')"
