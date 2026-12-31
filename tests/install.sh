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
        echo "$VERSION" >> "$FIXTURE/downloads"
        cp "$FIXTURE/binary" "$2"; echo "${3##*/}" > "$FIXTURE/asset" ;;
    *) exit 1 ;;
esac
STUB
chmod +x "$root/curl"
printf '#!/bin/sh\necho "ccr 99.0.0"\n' > "$root/binary"
case "$(uname -s)" in Darwin) os=macos ;; Linux) os=linux ;; esac
case "$(uname -m)" in arm64|aarch64) arch=arm64 ;; x86_64) arch=x86_64 ;; esac
asset=ccr-$os-$arch
export ASSET="$asset"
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

# A pipe must never be treated as consent or lose any of its input.
cp "$1" "$root/installed"
: > "$root/checks"
: > "$root/downloads"
printf 'yes\n' | "$root/installed" stats > "$root/out" 2> "$root/err"
grep -q 'Total: 0 sessions' "$root/out"
test ! -s "$root/err"
test ! -s "$root/checks"
cmp "$root/installed" "$1"

# Exercise the real terminal path before replacing the test executable.
python3 - "${version#ccr }" <<'PY'
import hashlib
import os
import pty
import select
import subprocess
import sys
from pathlib import Path

root = Path(os.environ["FIXTURE"])
exe = root / "installed"
original = exe.read_bytes()
current = sys.argv[1]
normal = ["stats"]
report = "Total: 0 sessions"


def launch(args, reply=None, *, version="99.0.0", checked=True, status=0, **env):
    checks = root / "checks"
    checks.write_text("")
    master, slave = pty.openpty()
    try:
        if reply is not None:
            os.write(master, (reply + "\n").encode())
        proc = subprocess.run(
            [exe, *args], stdin=slave, stdout=slave, stderr=slave, timeout=10,
            env=dict(os.environ, VERSION=version, NO_COLOR="1", **env),
        )
        output = b""
        while select.select([master], [], [], 0)[0]:
            output += os.read(master, 8192)
    finally:
        os.close(slave)
        os.close(master)
    assert proc.returncode == status, (proc.returncode, output)
    assert checks.read_text().splitlines() == ([version] if checked else []), output
    return output.decode()


for flag in ("--version", "--help"):
    launch([flag], checked=False)
assert report in launch(normal, checked=False, CCR_NO_AUTO_UPDATE="1")
for version in (current, "0.0.1", "offline", "99.0.0-rc"):
    out = launch(normal, version=version)
    assert report in out and "Update now?" not in out, out

out = launch([], "n", status=1)
assert "no sessions found" in out and "Update now?" in out, out
for answer in ("n", "No", "", "maybe\nn"):
    out = launch(normal, answer)
    assert f"v{current} → v99.0.0" in out and out.index("Update now?") < out.index(report), out
    assert exe.read_bytes() == original
assert not (root / "downloads").read_text()

# An accepted but corrupt download must fall back to the original command.
binary = root / "binary"
binary.write_text("corrupt")
out = launch(normal, "y")
assert "Update failed" in out and report in out and exe.read_bytes() == original, out

# A successful update immediately runs the requested command with the same arguments.
binary.write_text("""#!/bin/sh
if [ "$1" = --version ]; then echo "ccr 99.0.0"; exit 0; fi
printf 'new command'
printf ' <%s>' "$@"
exit 23
""")
digest = hashlib.sha256(binary.read_bytes()).hexdigest()
(root / "sums").write_text(f"{digest}  {os.environ['ASSET']}\n")
out = launch(["resume", "id with spaces", "--force"], "YES", status=23)
assert "new command <resume> <id with spaces> <--force>" in out, out
assert exe.read_bytes() == binary.read_bytes()
PY
