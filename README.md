# Leash

An Omarchy bar widget for the **daWg Slay 50** wireless mouse. It shows the
battery in the bar, and clicking it opens a card where you change the mouse's
settings. No Windows app, no Wine.

![Leash settings card](preview.png)

What it does:

- Battery percentage in the bar, updated whenever the mouse reports it
- Polling rate: 125, 250, 500 or 1000 Hz
- DPI: 1 to 6 stages, each 50 to 12000 DPI, which stage is active, and each stage's colour
- Live updates when you press the DPI button on the mouse
- Button remapping for every button except left click: mouse buttons, media keys, DPI cycle, and any keyboard shortcut (`ctrl+shift+t`, `super+f5`, ...)
- Simple macros: a sequence of keys with optional delays, played on one press

Everything is saved on the mouse itself, so it keeps working on other computers.

## How it talks to the mouse

The settings protocol was worked out from the official Windows app, and then
confirmed by recording that app's USB traffic while it changed each setting.
Leash only sends frames that match that recording byte for byte, and it reads
each setting back after writing it to check the mouse kept it. The details are
in [docs/PROTOCOL.md](docs/PROTOCOL.md), and the raw capture is in
[docs/capture-official-app.txt](docs/capture-official-app.txt).

Some things the official app has code for are left out on purpose: lighting,
lift-off distance, ripple control, angle snap, motion sync, debounce, sleep
time and factory reset. The app never sends those for this mouse, so there's
nothing confirmed to copy, and guessing bytes at a mouse's firmware isn't worth
the risk.

Left click can't be remapped from the card, the same lock the official app
has, so you can't remap away the click you need to undo it.

## Requirements

- Omarchy 4.5 or newer
- A daWg Slay 50 with its 2.4 GHz receiver (USB ID `089d:062f`). The cabled
  mode (`088d:062e`) is recognised but hasn't been tested.
- Rust, to build the small helper program: `sudo pacman -S rust`

## Install

```sh
omarchy plugin add https://github.com/TheMridul/leash.git
~/.config/omarchy/plugins/io.github.themridul.leash/install.sh
omarchy bar put io.github.themridul.leash --section right
```

`install.sh` builds the helper, copies `leash` and `leash-watch` to
`~/.local/bin`, and installs one udev rule, `/etc/udev/rules.d/70-leash.rules`.
That rule gives the user logged in at the machine access to the mouse's
settings interface only. It asks for `sudo` once, for that rule.

## Use

Click the mouse icon in the bar. If the card says the mouse is asleep, move it
and press Retry.

The helper also works from a terminal:

```sh
leash get                          # show everything
leash set rate 1000
leash set dpi 2 1600               # stage 2 to 1600 DPI
leash set dpi-active 2
leash set color 2 '#00ff00'
leash set button side-forward key:ctrl+t
leash set button side-back back
leash set macro top h e l l o
leash watch --json                 # battery and DPI events, never sends anything
```

`leash --help` lists every button name and action.

## Remove

```sh
~/.config/omarchy/plugins/io.github.themridul.leash/uninstall.sh
omarchy plugin remove io.github.themridul.leash
```

Settings you saved stay on the mouse.

## Tests

Run these from the project root on Linux. The Rust tests use captured reports,
temporary sysfs directories and local sockets. You can leave the mouse unplugged.

```sh
cargo fmt --manifest-path helper/Cargo.toml --check
cargo clippy --manifest-path helper/Cargo.toml --locked --all-targets -- -D warnings
cargo test --manifest-path helper/Cargo.toml --locked
shellcheck install.sh uninstall.sh helper/contrib/leash-watch tests/install.sh
sh tests/install.sh
```

The shell test uses a stand-in for Cargo and runs both scripts with `DESTDIR`
set to a temporary directory. With `DESTDIR` set, the scripts put all paths
under that directory and skip sudo and udev reloads.

## Not affiliated

Leash is an independent project and isn't made or endorsed by daWg. Use it at
your own risk. It's released under the MIT licence.
