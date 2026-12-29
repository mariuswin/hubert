# Vendored crates

## gpui_platform_linux 0.3.0

GPUI's Linux backend from crates.io (Apache-2.0, see its `LICENSE-APACHE`),
used through `[patch.crates-io]` in the workspace `Cargo.toml`, with two
changes.

`gpui-platform-linux-keycode.patch`: `keystroke_from_xkb`, which
builds every key event on Wayland and X11, stores the event's xkb keycode,
and `gpui_platform_linux::last_key_code()` returns it. Hubert reads it while
dispatching the key, so shortcuts can match physical key positions
(DESIGN.md, "Input and keymaps").

GPUI's `Keystroke` has no field for the keycode, and adding one would mean
patching `gpui` itself, so the code travels beside the event. Both backends
dispatch a key event synchronously right after building it, so the stored
code belongs to the event being handled.

`gpui-platform-linux-keymap-order.patch`: on Wayland, a modifiers or key
event that arrives before the keymap is dropped instead of panicking. River
sends modifiers before the keymap when it runs nested in another desktop
(Schemium's `nix run .#nested`); unpatched, Hubert crashed as its first
window opened.

To update: copy the new release from `~/.cargo/registry/src/*/`, apply the
patches (`patch -p1` from inside the crate, adjusting paths), bump the
pinned versions.

## mitex specs (Typst files)

`vendor/mitex/`: the Typst definitions LaTeX formulas need after the
`mitex` crate converts them, from `@preview/mitex:0.2.4` (Apache-2.0), with
its GPL-3.0 `xarrow` import replaced. See `vendor/mitex/README.md`.
