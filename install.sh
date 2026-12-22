#!/bin/bash
# Builds the leash helper, installs it to ~/.local/bin, and installs a udev
# rule so your user can talk to the mouse. Asks for sudo only for the rule.
set -euo pipefail
# DESTDIR stages both the user files and rule without touching live udev.
root=${DESTDIR:-}
if [[ -n $root && $root != /* ]]; then root=$PWD/$root; fi
bin=$root$HOME/.local/bin
cd -- "$(dirname "$0")"

if ! command -v cargo >/dev/null; then
  echo "leash needs Rust to build its helper. Install it with: sudo pacman -S rust" >&2
  exit 1
fi

echo "Building the helper..."
target=${CARGO_TARGET_DIR:-helper/target}
CARGO_TARGET_DIR="$target" cargo build --release --locked --manifest-path helper/Cargo.toml

mkdir -p "$bin"
install -m 755 "$target/release/leash" "$bin/leash"
install -m 755 helper/contrib/leash-watch "$bin/leash-watch"
echo "Installed leash and leash-watch to $bin"

rule=$root/etc/udev/rules.d/70-leash.rules
if [[ -n $root ]]; then
  install -Dm 644 helper/contrib/70-leash.rules "$rule"
  echo "Staged leash under $root"
  exit 0
fi
if ! cmp -s helper/contrib/70-leash.rules "$rule" 2>/dev/null; then
  echo "Installing $rule (needs sudo) so your user can open the mouse's settings interface."
  sudo install -m 644 helper/contrib/70-leash.rules "$rule"
  sudo udevadm control --reload
  sudo udevadm trigger --subsystem-match=hidraw --action=change
fi

echo "Done. Add the widget to your bar with: omarchy bar put io.github.themridul.leash --section right"
