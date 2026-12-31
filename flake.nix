{
  description = "Hubert: a GUI text editor in Rust (GPUI), programmable in Scheme (Guile)";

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
            # Guile, embedded (libguile and the Scheme modules it loads).
            guile
          ];
        in {
          default = pkgs.mkShell {
            nativeBuildInputs = with pkgs; [
              (rust-bin.fromRustupToolchainFile ./rust-toolchain.toml)
              pkg-config
              cmake
              clang
              python3
              # Searches run these (app/src/search/sources.rs).
              ripgrep
              fd
              # The .vc folder (its tests run jj; without it they are skipped).
              jujutsu
              # Shell pages run Bash with its completion, which the plain
              # bash of a build has not.
              bashInteractive
            ];
            buildInputs = runtimeLibs ++ (with pkgs; [
              alsa-lib
              openssl
              zstd
              gst_all_1.gstreamer
              gst_all_1.gst-plugins-base
              tree-sitter
            ]);
            LIBCLANG_PATH = "${pkgs.llvmPackages.libclang.lib}/lib";
            LD_LIBRARY_PATH = pkgs.lib.makeLibraryPath runtimeLibs;
            # Tree-sitter grammars and highlight queries matching the pinned
            # helix-core (helix 25.07.1 in nixpkgs).
            HELIX_RUNTIME = "${pkgs.helix.runtime}";
          };
        });
    };
}
