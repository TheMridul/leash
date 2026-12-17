#!/bin/bash
# Builds the leash helper, installs it to ~/.local/bin, and installs a udev
# rule so your user can talk to the mouse. Asks for sudo only for the rule.
set -euo pipefail
cd "$(dirname "$0")"

if ! command -v cargo >/dev/null; then
  echo "leash needs Rust to build its helper. Install it with: sudo pacman -S rust" >&2
  exit 1
fi

echo "Building the helper..."
cargo build --release --locked --manifest-path helper/Cargo.toml

mkdir -p "$HOME/.local/bin"
install -m 755 helper/target/release/leash "$HOME/.local/bin/leash"
install -m 755 helper/contrib/leash-watch "$HOME/.local/bin/leash-watch"
echo "Installed leash and leash-watch to ~/.local/bin"

rule=/etc/udev/rules.d/70-leash.rules
if ! cmp -s helper/contrib/70-leash.rules "$rule" 2>/dev/null; then
  echo "Installing $rule (needs sudo) so your user can open the mouse's settings interface."
  sudo install -m 644 helper/contrib/70-leash.rules "$rule"
  sudo udevadm control --reload
  sudo udevadm trigger --subsystem-match=hidraw --action=change
fi

echo "Done. Add the widget to your bar with: omarchy bar put io.github.themridul.leash --section right"
