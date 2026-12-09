# otter-panel-gui

The read-only window over the collector's view: every Otter node on this tailnet, what each one says about itself, and the fleet's session count. It writes nothing but its own state.

The contract it reads lives in [charliemartin0/otter](https://github.com/charliemartin0/otter) (`docs/panel.md`). This crate consumes that JSON. It does not define it.

    cargo build --locked -p otter-panel-gui
    OTTER_PANEL_SOCKET=/run/otter/panel.sock ./target/release/otter-panel-gui

`cargo vendor` cannot build the pinned Rune revision. Use `--locked` against the git pin in `rune-pin.toml`. See the repo README.
