#!/bin/sh
# Exercise the real scripts, with all destinations and the build under mktemp.
set -eu
repo=$(CDPATH='' cd -- "$(dirname "$0")/.." && pwd)
tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT
trap 'exit 1' HUP INT TERM

unset CARGO_TARGET_DIR
export HOME="$tmp/test home" XDG_CACHE_HOME="$tmp/test cache"
export DESTDIR="$tmp/staged root"
src="$tmp/plugin copy"
mkdir -p "$src/helper" "$tmp/bin"
cp "$repo/install.sh" "$repo/uninstall.sh" "$src/"
cp -R "$repo/helper/contrib" "$src/helper/"
export PATH="$tmp/bin:$PATH"

# No root operations or live udev commands, even if staging regresses.
cat > "$tmp/bin/sudo" <<'SH'
#!/bin/sh
echo "Unexpected privileged command: $*" >&2
exit 1
SH
cp "$tmp/bin/sudo" "$tmp/bin/udevadm"
cat > "$tmp/bin/cargo" <<'SH'
#!/bin/sh
set -eu
[ "$*" = "build --release --locked --manifest-path helper/Cargo.toml" ]
[ "${FAIL_BUILD:-}" != 1 ] || exit 42
target=${CARGO_TARGET_DIR:-helper/target}
mkdir -p "$target/release"
printf '%s\n' 'fresh binary' > "$target/release/leash"
SH
chmod +x "$tmp/bin/"*

bin="$DESTDIR$HOME/.local/bin"
rule="$DESTDIR/etc/udev/rules.d/70-leash.rules"
cache="$DESTDIR$XDG_CACHE_HOME/leash.json"
cd "$tmp"
if FAIL_BUILD=1 "$src/install.sh"; then
  echo 'Install succeeded after a failed build' >&2
  exit 1
fi
test ! -e "$bin/leash"
test ! -e "$rule"

"$src/install.sh"
cmp "$src/helper/target/release/leash" "$bin/leash"
cmp "$src/helper/contrib/leash-watch" "$bin/leash-watch"
cmp "$src/helper/contrib/70-leash.rules" "$rule"
test "$(stat -c %a "$bin/leash")" = 755
test "$(stat -c %a "$bin/leash-watch")" = 755
test "$(stat -c %a "$rule")" = 644
test ! -e "$HOME/.local/bin/leash"

# Reinstall repairs changed files. Uninstall preserves neighbours.
printf 'old rule\n' > "$rule"
# A custom Cargo output directory must win over a stale default build.
printf 'stale binary\n' > "$src/helper/target/release/leash"
export CARGO_TARGET_DIR="$tmp/custom target"
"$src/install.sh"
cmp "$CARGO_TARGET_DIR/release/leash" "$bin/leash"
cmp "$src/helper/contrib/70-leash.rules" "$rule"
# Run the installed wrapper against a simulated event stream.
mkdir -p "$(dirname "$cache")"
printf '%s\n' '{"available":true,"percentage":40}' > "$cache"
cat > "$bin/leash" <<'SH'
#!/bin/sh
[ "$*" = "watch --json --device fake" ] || exit 1
echo '{"available":true,"percentage":75}'
echo '{"dpi":{"active":2,"count":5}}'
echo '{"available":false}'
exit 3
SH
status=0
HOME="$DESTDIR$HOME" XDG_CACHE_HOME="$DESTDIR$XDG_CACHE_HOME" \
  "$bin/leash-watch" --device fake > "$tmp/events" || status=$?
test "$status" = 3
diff -u - "$tmp/events" <<'EVENTS'
{"available":true,"percentage":40}
{"available":true,"percentage":75}
{"dpi":{"active":2,"count":5}}
{"available":false}
EVENTS
test "$(cat "$cache")" = '{"available":true,"percentage":75}'

touch "$bin/other" "$(dirname "$rule")/other.rules"
"$src/uninstall.sh"
"$src/uninstall.sh"
for file in "$bin/leash" "$bin/leash-watch" "$cache" "$rule"; do
  test ! -e "$file"
done
test -e "$bin/other"
test -e "$(dirname "$rule")/other.rules"

unset XDG_CACHE_HOME
mkdir -p "$DESTDIR$HOME/.cache"
touch "$DESTDIR$HOME/.cache/leash.json"
"$src/uninstall.sh"
test ! -e "$DESTDIR$HOME/.cache/leash.json"
echo 'Installer tests passed'
