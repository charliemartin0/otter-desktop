# otter-installer-gui — the window over the console installer

The graphical installer's window. It asks the same questions the console asks and
then runs **the same program**: `otter-installer`, from
[charliemartin0/otter](https://github.com/charliemartin0/otter). It is a front
end, not a second installer.

How it reaches a machine — cage, the tty1 unit, `otter.gui=0`, the tty2 escape
hatch — is the distro's business and stays there (the `otter-installer-gui`
package in `charliemartin0/otter`). This crate is the binary.

```
cargo run -p otter-installer-gui           # the window (needs a compositor or cage)
cargo test --locked -p otter-installer-gui # the rules that can be wrong without a disk
```

`OTTER_INSTALLER` overrides the installer path the window runs (default
`/usr/bin/otter-installer`); the tests use it.

## What it decides: nothing

Every fact on every screen comes from `otter-installer --describe --json` in the
distro repo: the disks, each refusal sentence verbatim, the firmware mode, the
boot chain the install would write, the ESP candidates, and which disk carries
the live session (`medium`). The install itself is that program with flags:

```
otter-installer --auto --disk <dev> --role <role> --hostname <host> \
                --no-reboot --progress-fd 3
```

`--progress-fd 3` is how the phase list is the installer's own phase machine
rather than a parse of prose, and `--no-reboot` keeps the finish screen in the
window.

The rule that follows: **a screen that would have to re-implement a rule does not
exist.** A refused disk shows `target_problem`'s sentence and cannot be selected;
a document that says `model: null` shows no model rather than a `?`.

## Screens

| # | Screen | Source of truth |
|---|--------|-----------------|
| 1 | **Plan** — every whole disk, its partitions, its refusal, the live medium, "already has an Otter root", firmware and boot chain | `--describe` |
| 2 | **Role** — server or client, with the host-name default each carries | the installer's role defaults |
| 3 | **Confirm** — disk, role, host name, firmware, boot chain and ESP, and the erase sentence | `--describe` + the answers |
| 4 | **Installing** — the six phases, pending/running/done with elapsed seconds; a phase a newer installer adds is shown, not dropped | `--progress-fd` |
| 5 | **Done / Failed** — reboot, or the phase that stopped with its exit code | `--progress-fd` + the exit status |

Not here yet, and deliberately: the **keyboard layout** screen (it sets the
distro's one `KEYBOARD_LAYOUT` variable and writes none of the three files), the
**typed host-name field** (Rune at the pinned revision has no text element — the
buffer is drawn by hand from key events), and the **tailnet** step (it consumes
`otter-tailnet`, never `tailscale`).

## Tests

`cargo test --locked -p otter-installer-gui`:

- the `--describe` document parses and carries the boot chain and the medium flag;
- a refused disk cannot be selected, a blank one can, and the first usable disk is
  preselected;
- an unknown model is absent and never a `?`;
- the flags sent to the installer are exactly the decisions (no more, no less);
- the flow walks plan → role → confirm and back;
- progress events build the phase list, an unknown phase is shown, a failure
  names its phase and exit code, and a non-zero exit with no event still says why;
- a missing installer is an error on the plan screen, not an empty disk list.

`tests/describe.json` is a real capture from `otter-installer --describe --json`
on the machine the window was written on. The flow tests append one blank disk to
that same document rather than inventing a shape.

## Proof, not a claim

The window was proven on a KVM guest before it moved here: the distro's
`pkg/otter-installer-gui/tests/guest/run.sh` lays down a minimal Arch root with
`pacman --root`, boots it as the initramfs, starts seatd and cage on virtio-gpu,
and screendumps the plan screen through lavapipe — including a disk the installer
refuses, with its own sentence on the card. That harness lives with the package
because it builds the package's binary; this crate is tested by `cargo test`.

## The pin

`rune-pin.toml` at the workspace root is the one revision. `cargo vendor` cannot
build it (`rune-text` includes fonts from a sibling crate path), so builds use the
pinned git revision with `--locked`. Do not retype the pin in a member, and do not
add a second revision.
