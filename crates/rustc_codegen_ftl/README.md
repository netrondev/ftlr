# The plugin for rustc

This was the first step towards ftlr: a plugin that replaces LLVM in rustc by ftlr's optimizer and code
generator. It keeps rustc's own frontend, with its borrow checker and error messages, and so can be about
3 times faster than a release build with LLVM, but not 20 times. It gets less attention than the compiler
of its own that the [main README](../../README.md) is about.

    source -> rustc (parse, types, borrow check, MIR) -> ftl-ir -> ftl-opt -> ftl-x64 -> .o

## Use

It needs the nightly of 2026-12-27 with its internals:

    rustup toolchain install nightly-2026-12-27 --component rustc-dev,llvm-tools,rust-src
    cargo +nightly-2026-12-27 build --release -p rustc_codegen_ftl

In the directory of a package, with `FTLR` set to that of ftlr:

    export LD_LIBRARY_PATH=$(rustc +nightly-2026-12-27 --print sysroot)/lib
    export RUSTFLAGS="-Zcodegen-backend=$FTLR/target/release/librustc_codegen_ftl.so"
    CARGO_PROFILE_DEV_PANIC=abort cargo +nightly-2026-12-27 build

`LD_LIBRARY_PATH` is needed because build scripts that run `rustc` otherwise cannot find its libLLVM.

Most unsupported things give a warning and trap if they are reached. Cargo hides warnings from
dependencies; `cargo build -vv 2>&1 | grep ftl:` shows them.

`-Cllvm-args=trust-deps` in `RUSTFLAGS` skips borrow checking, well-formedness and other checks that can only
report errors, and type checking of functions nobody asks for, in dependencies but not in the workspace's
own crates. It is off by default because a dependency that rustc would reject is then compiled anyway.

## Gaps

- **Panics abort** after printing their message: `catch_unwind` and `#[should_panic]` do not work and
  destructors do not run. Use `-Cpanic=abort`.
- No debug info, LTO, `global_asm!`, naked functions, `f16`/`f128` arithmetic or C-variadic definitions.
- Inline assembly: only empty templates, comments and the `cpuid` sequence in `core::arch`.
- Common SSE and AVX2 operations are single instructions; the rest work one lane at a time. Some
  `core::arch` functions are missing.
- x86-64 Linux only.

## Speed

ripgrep, clean build, CPU seconds (user + sys), median of 3 runs in one session (rustc 1.103 nightly
2026-12-26, 12 threads, `panic=abort`):

| | LLVM | ftl | ftl, `trust-deps` |
|---|---|---|---|
| debug build | 29.4 | 25.1 | 21.7 |
| release build | 99.7 | 29.9 | 26.8 |

`cargo check` alone takes 18.9 s: that is rustc's frontend, which the plugin keeps. No backend can make the
whole build faster than that, which is why ftlr has a frontend of its own.
