# hyprscreen

Brightness and blue-light control for [Hyprland](https://hyprland.org), written in Rust.
A native GTK4/libadwaita app plus a small daemon, CLI, schedules and a Waybar module. No hyprsunset needed.

It speaks the compositor's native `hyprland-ctm-control-v1` protocol (the same one hyprsunset uses),
so it works on any monitor, including desktop screens with no backlight, and costs ~nothing at idle.

- **Colour temperature** (1000–10000 K, 6500 = neutral) and **brightness** (10–100 %), applied to every output.
- **Schedules** (add, edit, remove from the app or the CLI): time slots in which the filter is on, wrapping past midnight (`20:00-07:00`), with smooth fades.
- **Manual override** at any time (`set`, `brightness +5`, `toggle`) until you go back to `auto`.
- Remembers `off` across restarts, hot-reloads the config, re-applies when a monitor is plugged in.
- JSON status for Waybar or any other UI.

> Brightness is a software dimming (it scales the colour transform), not DDC/CI. It lowers light emitted by the
> panel's pixels but not the backlight. That is the price of working everywhere with no `i2c` setup.

## Install

Arch Linux (builds the latest `main`):

```sh
git clone https://github.com/daniel-baf/hyprscreen
cd hyprscreen/packaging/aur/hyprscreen-git
makepkg -si
```

From source (needs `gtk4` and `libadwaita`; add `--no-default-features` for daemon + CLI only):

```sh
cargo install --git https://github.com/daniel-baf/hyprscreen
```

Then open **Hyprscreen** from your launcher (or run `hyprscreen-gui`). The app starts the daemon for you; to have
it running from login, see below.

Requires Hyprland with `hyprland_ctm_control_v1` (≥ 0.41). **Do not run hyprsunset at the same time**: only one client may own the
colour transform, and the daemon will tell you if it is blocked.

Start it with Hyprland:

```lua
-- hyprland.lua (inside your autostart block)
hl.exec_cmd("hyprscreen daemon")
```
```ini
# hyprland.conf
exec-once = hyprscreen daemon
```

## Usage

```sh
hyprscreen status [--json | --waybar]
hyprscreen set -t 4000 -b 80     # fixed look until `auto`
hyprscreen brightness +5         # also: 70, -5
hyprscreen temp -250             # also: 4500, +250
hyprscreen off                   # neutral screen
hyprscreen toggle                # off <-> auto
hyprscreen auto                  # follow the schedule (alias: on)

hyprscreen schedule list
hyprscreen schedule add --from 20:00 --to 07:00 -t 4500 -b 90
hyprscreen schedule edit 1 --from 21:00 -b 80   # change only what you pass
hyprscreen schedule remove 1
hyprscreen schedule clear
```

First run writes `~/.config/hyprscreen/config.toml` with a night slot you can edit (`hyprscreen reload` to apply):

```toml
fade_secs = 3.0     # fade when a slot starts/ends

[[slot]]
start = "20:00"
end = "07:00"       # end < start wraps past midnight
temperature = 4500
brightness = 90
```

Outside every slot the screen is neutral. If slots overlap, the first one listed wins.

## Waybar

```jsonc
"custom/hyprscreen": {
  "exec": "hyprscreen status --waybar",
  "return-type": "json",
  "interval": 5,
  "on-click": "hyprscreen toggle",
  "on-scroll-up": "hyprscreen brightness +5",
  "on-scroll-down": "hyprscreen brightness -5"
}
```

CSS classes: `night`, `idle`, `manual`, `off`, `offline`.

## How it works

The daemon binds `hyprland_ctm_control_manager_v1` and every `wl_output`, then sends a diagonal 3×3 matrix
(per-channel gain = black-body ratio for the temperature × brightness). The CLI talks to it as line-delimited JSON
over `$XDG_RUNTIME_DIR/hyprscreen.sock`, so other front-ends can drive it too. If the daemon dies, the compositor
resets the screen to neutral by itself.

## Development

```sh
cargo test      # colour maths, schedules, config, engine/fades (Wayland is faked)
cargo clippy --all-targets
```

`protocols/hyprland-ctm-control-v1.xml` is vendored from
[hyprland-protocols](https://github.com/hyprwm/hyprland-protocols) under its own BSD-3-Clause licence.

## License

MIT
