#!/bin/sh
set -eu

# Simulate GitHub Releases without touching the actual installation or network.
root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT
export PATH="$root:$PATH" CCR_INSTALL_DIR="$root/bin with spaces"
export FIXTURE="$root" VERSION=99.0.0
cat > "$root/curl" <<'STUB'
#!/bin/sh
set -eu
while [ "$1" != -o ]; do shift; done
case "$2" in
    /dev/null) echo "https://github.com/jonasrohw/ccr/releases/tag/v$VERSION" ;;
    */SHA256SUMS) cp "$FIXTURE/sums" "$2" ;;
    */ccr) cp "$FIXTURE/binary" "$2"; echo "${3##*/}" > "$FIXTURE/asset" ;;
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
cmp "$root/installed" "$1"
echo broken >> "$root/binary"
if "$root/installed" update; then exit 1; fi
cmp "$root/installed" "$1"
printf '#!/bin/sh\necho "ccr 99.0.0"\n' > "$root/binary"
"$root/installed" update
cmp "$root/installed" "$root/binary"
