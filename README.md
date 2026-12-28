# ftlr

**A Rust compiler for short build times.** It takes the place of rustc while you develop: the same packages, the same
cargo commands, a fraction of the wait.

    cargo ftlr build
    cargo ftlr run
    cargo ftlr test

| Seconds, on 8 cores | `cargo build` | `cargo build --release` | `cargo ftlr build` |
|---|--:|--:|--:|
| **ripgrep**, from nothing | 3.4 | 7.1 | **1.9** |
| after a change | 0.29 | 2.2 | **0.25** |
| **starship**, from nothing | 22.6 | 110 | **9.4** |
| after a change of `main.rs` | 0.49 | 90 | **0.29** |
| after a change of a module in its library | 2.0 | | 2.3 |
| **a CAD program** with more than 800 crates, from nothing | 611 | | **189** |
| after a change of `main.rs` | 6 to 14 | | **1.8** |

ftlr optimizes, so the fair comparison is with `--release`: it is 3.7 to 12 times as fast for ripgrep and starship from nothing. It is also
about 2 times as fast as a debug build from nothing, whose programs are far slower. (The CAD program has its dependencies optimized
in debug builds, too.) After a change, [only what is new](#after-a-change) is compiled. On one core ripgrep takes 4.2 s from nothing, and
39.3 s with `--release` ([how this was measured](tools/README.md)).

ftlr compiles a program together with everything that it uses, the standard library included, in one process
and straight to machine code. It has its own front end, written for this, and a back end that began as a Rust port of
[FTLC](https://github.com/rysana-os/ftlc), the fast C and C++ compiler. [How it works](docs/how-it-works.md) tells
more about it.

> **ftlr is experimental, and it does not replace rustc.** It has no borrow checker, so it accepts programs that rustc
> refuses. Use it to build, run and test while you work, let `cargo check` find mistakes, and make what you give to
> others with `cargo build --release`.

## Install

You need Linux on x86-64, a C compiler (`cc`), `curl`, `tar` with `xz`, and Rust 1.101 or later from [rustup](https://rustup.rs).

    git clone https://github.com/netrondev/ftlr && cd ftlr
    cargo install --profile dist --path crates/cargo-ftlr

The first `cargo ftlr build` downloads the source of the standard library (6 MB, from static.rust-lang.org) and gets
it ready, which takes some seconds and up to 1 GB in `~/.cache/ftlr`. `cargo ftlr setup` does that ahead of time. To remove
all of it, delete that directory and `cargo uninstall cargo-ftlr`.

## Use

Put `ftlr` between `cargo` and the command. Options go where they always do:

    cargo ftlr build --workspace --features extra
    cargo ftlr run --example demo -- --port 8000
    cargo ftlr test parser::
    cargo ftlr bench

What it builds goes to `target/ftlr`, so it does not disturb what rustc builds, or rust-analyzer. Nothing in your package
has to change. Settings of the profile that change what a program does (`debug-assertions`, `overflow-checks`, `panic`)
count; those that only change how fast it is do not, as ftlr always optimizes.

Programs run almost as fast as those of `cargo build --release`: 65 small benchmarks take 1.2 times as long (the median).

### After a change

At the end of a debug build, ftlr leaves all that it has in memory in a file, while you go on. The next build starts from
there: a changed crate, a new dependency, or a function of one that nothing called before costs only what is new.
This is for the `dev` and `test` profiles, takes some 0.2 to 2 GB (12 GB for the CAD program above) in `target/ftlr` for each program, and stops at four
programs. `cargo ftlr clean` removes it. It needs 10 GB of free disk, and enough free memory for all of the program
at once; without that, each build is one from nothing. When the system has not kept the file in memory, as after a restart, the first
change takes longer: 9 s for the CAD program.

| Variable | |
|---|---|
| `FTLR_KEPT` | how many programs are kept ready for the next build (4; 0 turns that off) |
| `FTLR_JOBS` | how many programs are compiled at the same time (as many as fit in memory) |
| `FTL_MEMORY` | the most GB that one compilation may take (without it, ftlr stops before the system runs out) |
| `FTLR_HOME` | where the standard library is kept, instead of `~/.cache/ftlr` |

## What works

- Rust 2015 to 2024 as of the nightly of 2026-12-27, whose standard library it uses. The library itself is
  compiled from its unmodified source, and all 1,041 tests of `core` and 1,866 of `alloc` that ftlr can compile
  pass (six files of those for `core` need features that are missing).
- `macro_rules!`, derives, attribute macros and function-like macros (they are compiled by ftlr, too), and build scripts.
- async, trait objects, const evaluation, generic constants, unwinding, threads and thread-locals, SIMD from
  `core::arch`, inline assembly, and libraries in C or C++ that a build script compiles.
- Programs, tests, benchmarks and examples; libraries for other languages (`cdylib`, `staticlib`).

How that was checked:

| | |
|---|---|
| the tests of 146 popular crates, among them serde, tokio, regex, rand, syn and hyper | 25,811 of 25,869 of those that pass with rustc |
| 45 programs from crates.io | all build and start (as with rustc, zellij needs `--release`, and atuin a setting for nightly compilers) |
| rustc's own run-pass tests | 2,419 of 2,424 pass |
| a CAD program with more than 800 crates and 490,000 functions | works; it compiles from nothing in 3 min 9 s |
| ftlr | compiles itself |

## What does not

- **Mistakes are not reported reliably.** There is no borrow checker and no check of lifetimes, visibility or unsafe code,
  and there are no warnings. A `match` that forgets a variant and a `const _: () = assert!(..)` that is false are accepted, too.
  When something does not compile, `cargo check` has the better message.
- **Only Linux on x86-64**, and no other targets.
- **No debug information.** Backtraces have the names of functions, but debuggers and profilers cannot show lines.
- **Documentation tests** are not run (`cargo test --doc` still works).
- `f16` and `f128`, coroutines and some other unstable features are missing, and so is the calling convention of Windows (`extern "win64"`).
- Of rustc's own tests, two want futures to be exactly as large as rustc makes them, one wants its names of closures in futures, one
  has functions with the rules of Windows, and one expects that rustc forgets to drop a value, which ftlr does not.
- Tests that depend on the optimizer of rustc fail, such as the proofs of the crate `no-panic`, and so do those that compare
  error messages of the compiler (`trybuild`).

It takes memory: compiling ripgrep needs 0.7 GB, starship 2.3 GB, and the CAD program 17 GB (10 GB if it leaves no image for the next build).

If a package builds with rustc and not with ftlr, that is a bug in ftlr. Please report it, with the name of the package.

## Working on ftlr

    cargo test                   # about a minute, needs only stable Rust
    cargo build --release

[How it works](docs/how-it-works.md) has the parts, the tests and the variables that help to find mistakes, and
[tools](tools/README.md) what ftlr is measured and compared with. The back end can also be used as
[a plugin for rustc](crates/rustc_codegen_ftl/README.md) in place of LLVM.

## Credits

The back end of ftlr, and the idea that a compiler can be this fast, come from
**[FTLC](https://github.com/rysana-os/ftlc)** by Rysana, Inc.: the intermediate representation, the register allocator, the
encoder and most passes of the optimizer are ports of its code or derive from it. ftlr is an independent project, neither made
nor endorsed by Rysana. [NOTICE.md](NOTICE.md) has the details and FTLC's license.

The standard library, cargo and the linker are those of the [Rust project](https://www.rust-lang.org), whose tests also
found many of our mistakes.

## License

Either of the [Apache License, Version 2.0](LICENSE-APACHE) or the [MIT license](LICENSE-MIT), at your option. Programs
compiled by ftlr do not come under any condition of these licenses.

Unless you state otherwise, any contribution that you submit for inclusion in ftlr, as defined in the Apache License, is
licensed as above, without any additional terms or conditions.
