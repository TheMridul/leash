#!/bin/bash
# Removes what install.sh added. Settings already saved on the mouse stay.
set -euo pipefail
rm -f "$HOME/.local/bin/leash" "$HOME/.local/bin/leash-watch" "${XDG_CACHE_HOME:-$HOME/.cache}/leash.json"
if [ -e /etc/udev/rules.d/70-leash.rules ]; then
  sudo rm -f /etc/udev/rules.d/70-leash.rules
  sudo udevadm control --reload
fi
echo "Removed the leash helper and udev rule. Remove the plugin with: omarchy plugin remove io.github.themridul.leash"
