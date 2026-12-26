;;; Guix development environment for Hubert, as named in ARCHITECTURE.md:
;;;
;;;   guix shell -m manifest.scm
;;;
;;; Not tested yet: the primary dev shell is flake.nix (see DEVIATIONS.md).
;;; GPUI 0.3.0 needs Rust >= 1.100 (rust-toolchain.toml); if Guix's rust is
;;; older, use rustup inside this shell or a newer Guix channel.

(specifications->manifest
 '("rust" "rust:cargo" "rust:tools"
   "gcc-toolchain" "pkg-config" "cmake" "clang" "python"
   ;; Extension language: Chez Scheme, embedded (set CHEZ_DIR to the
   ;; folder with libkernel.a, scheme.h and the boot files)
   "chez-scheme" "zlib" "lz4" "ncurses"
   ;; Video (milestone 7) and syntax (milestone 2)
   "gstreamer" "gst-plugins-base" "tree-sitter"
   ;; GPUI on Linux: Wayland, X11, Vulkan, fonts
   "wayland" "wayland-protocols" "libxkbcommon"
   "libx11" "libxcb" "libxcursor" "libxrandr" "libxi"
   "vulkan-loader" "mesa" "fontconfig" "freetype"
   "openssl" "alsa-lib" "zstd"))
