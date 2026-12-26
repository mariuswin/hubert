{
  description = "Hubert: a GUI text editor in Rust (GPUI), programmable in Scheme (Chez)";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    # GPUI tracks the latest stable Rust, often ahead of nixpkgs; the exact
    # toolchain is pinned in rust-toolchain.toml.
    rust-overlay = {
      url = "github:oxalica/rust-overlay";
      inputs.nixpkgs.follows = "nixpkgs";
    };
  };

  outputs = { self, nixpkgs, rust-overlay }:
    let
      systems = [ "x86_64-linux" "aarch64-linux" ];
      forAll = f: nixpkgs.lib.genAttrs systems (system:
        f (import nixpkgs { inherit system; overlays = [ rust-overlay.overlays.default ]; }));
    in {
      devShells = forAll (pkgs:
        let
          # Libraries GPUI loads at run time with dlopen (Vulkan, Wayland, X11, xkb).
          runtimeLibs = with pkgs; [
            vulkan-loader
            wayland
            libxkbcommon
            libx11
            libxcb
            libxcursor
            libxrandr
            libxi
            fontconfig
            freetype
          ];
        in {
          default = pkgs.mkShell {
            nativeBuildInputs = with pkgs; [
              (rust-bin.fromRustupToolchainFile ./rust-toolchain.toml)
              pkg-config
              cmake
              clang
              python3
            ];
            buildInputs = runtimeLibs ++ (with pkgs; [
              alsa-lib
              openssl
              zstd
              # Chez Scheme, embedded: libkernel.a links these.
              chez
              zlib
              lz4
              ncurses
              gst_all_1.gstreamer
              gst_all_1.gst-plugins-base
              tree-sitter
            ]);
            LIBCLANG_PATH = "${pkgs.llvmPackages.libclang.lib}/lib";
            LD_LIBRARY_PATH = pkgs.lib.makeLibraryPath runtimeLibs;
            # Tree-sitter grammars and highlight queries matching the pinned
            # helix-core (helix 25.07.1 in nixpkgs).
            HELIX_RUNTIME = "${pkgs.helix.runtime}";
            # Chez's embedding kit: libkernel.a, scheme.h and the boot files.
            CHEZ_DIR = "${pkgs.chez}/lib/csv${pkgs.chez.version}/${if pkgs.stdenv.hostPlatform.isAarch64 then "tarm64le" else "ta6le"}";
          };
        });
    };
}
