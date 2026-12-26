# mitex specs

The Typst definitions that LaTeX converted by the `mitex` crate refers to
(`frac`, `mitexsqrt`, ...), from the Typst package `@preview/mitex:0.2.4`
(<https://github.com/mitex-rs/mitex>, Apache-2.0, see `LICENSE`).

Changed: `specs/latex/standard.typ` imported `@preview/xarrow:0.2.0`
(GPL-3.0) for `\xrightarrow` and friends; it now defines `xarrow` with
Typst's `math.stretch` instead, and the KaTeX logo no longer uses the
symbol `kai`, which Typst 0.15 removed. Only `specs/prelude.typ` and
`specs/latex/standard.typ` are used; they are compiled into Hubert
(`media/src/math.rs`).
