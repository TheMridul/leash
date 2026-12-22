#!/bin/bash
# Removes what install.sh added. Settings already saved on the mouse stay.
set -euo pipefail
root=${DESTDIR:-}
bin=$root$HOME/.local/bin
cache=$root${XDG_CACHE_HOME:-$HOME/.cache}
rule=$root/etc/udev/rules.d/70-leash.rules
rm -f -- "$bin/leash" "$bin/leash-watch" "$cache/leash.json"
if [[ -n $root ]]; then
  rm -f -- "$rule"
  echo "Removed staged leash files from $root"
  exit 0
fi
if [[ -e $rule ]]; then
  sudo rm -f -- "$rule"
  sudo udevadm control --reload
fi
echo "Removed the leash helper and udev rule. Remove the plugin with: omarchy plugin remove io.github.themridul.leash"
