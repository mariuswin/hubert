;;; Guix development environment for Hubert: guix shell -m manifest.scm
;;; On Schemium use `dev`. GPUI 0.3.0 needs Rust >= 1.100.

(use-modules (gnu packages) (guix packages) (guix profiles) (guix utils))

(define compiler
  (let ((rust (specification->package "rust")))
    (if (version>=? (package-version rust) "1.100")
        rust
        ;; Use the same compiler as Schemium's Hubert package on older Guix.
        (let ((bin (search-path (parse-path (getenv "PATH")) "schemium")))
          (unless (search-path %load-path "my/rust.scm")
            (when bin
              (add-to-load-path (dirname (dirname (canonicalize-path bin))))))
          (unless (search-path %load-path "my/rust.scm")
            (error "Hubert needs Rust >= 1.100. Use guix shell -L /path/to/schemium -m manifest.scm"))
          (module-ref (resolve-interface '(my rust)) 'rust-1.100)))))

;; Keep Cargo paired with rustc. Bootstrap compilers may omit rust:tools.
(define toolchain
  (packages->manifest
   (cons* compiler (list compiler "cargo")
          (if (member "tools" (package-outputs compiler))
              (list (list compiler "tools")) '()))))

(define dependencies
  (specifications->manifest
   '("gcc-toolchain" "pkg-config" "cmake" "clang" "python"
     ;; Extension language: Guile, embedded (libguile through pkg-config;
     ;; guild compiles the built-in Scheme at build time)
     "guile"
     ;; Video (milestone 7) and syntax (milestone 2)
     "gstreamer" "gst-plugins-base" "tree-sitter"
     ;; GPUI on Linux: Wayland, X11, Vulkan, fonts
     "wayland" "wayland-protocols" "libxkbcommon"
     "libx11" "libxcb" "libxcursor" "libxrandr" "libxi"
     "vulkan-loader" "mesa" "fontconfig" "freetype"
     "openssl" "alsa-lib" "zstd")))

(concatenate-manifests (list toolchain dependencies))
