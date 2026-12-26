# Vendored crates

## gpui_platform_linux 0.3.0

GPUI's Linux backend from crates.io (Apache-2.0, see its `LICENSE-APACHE`),
used through `[patch.crates-io]` in the workspace `Cargo.toml`. The only
change is `gpui-platform-linux-keycode.patch`: `keystroke_from_xkb`, which
builds every key event on Wayland and X11, stores the event's xkb keycode,
and `gpui_platform_linux::last_key_code()` returns it. Hubert reads it while
dispatching the key, so shortcuts can match physical key positions
(ARCHITECTURE.md, "Input and keymaps").

GPUI's `Keystroke` has no field for the keycode, and adding one would mean
patching `gpui` itself, so the code travels beside the event. Both backends
dispatch a key event synchronously right after building it, so the stored
code belongs to the event being handled.

To update: copy the new release from `~/.cargo/registry/src/*/`, apply the
patch (`patch -p1` from inside the crate, adjusting paths), bump the pinned
versions.
