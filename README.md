# otter-desktop

This repo holds Otter's Rune applications. The panel window is here now. The welcome app and the installer window are the next residents. They start in this workspace (`apps/welcome`, `apps/installer`). They do not go back into [charliemartin0/otter](https://github.com/charliemartin0/otter), and they are not one repo per window.

[charliemartin0/otter](https://github.com/charliemartin0/otter) keeps the machine: the installer, the ISO, the collector, and the JSON contracts. It pins a commit of this repo and builds the panel package from that pin. The package is not part of the ISO set. A person installs it after the fact, from the distro's repo.

The JSON contracts stay in charliemartin0/otter. This repo consumes them. The panel reads the collector's view (`docs/panel.md` there) and does not carry a second copy of the schema.

## The Rune pin

`rune-pin.toml` is the distro's revision, copied. One revision. `scripts/check-rune-pin.sh` fails the tree when the workspace names another.

`cargo vendor` cannot build this Rune revision. `rune-text` includes its bundled fonts from a sibling crate (`include_bytes!("../../../rune/assets/Inter-Regular.ttf")`), and vendoring flattens that path away, so the build stops with `couldn't read .../rune/assets/Inter-Regular.ttf`. Builds use the pinned git revision with `--locked`. Do not vendor.

```
cargo build --locked -p otter-panel-gui
cargo test --locked -p otter-panel-gui
```

The binary is `otter-panel-gui`. It reads `OTTER_PANEL_SOCKET` (default `/run/otter/panel.sock`) and it is read-only: no shell, no start, no stop.
