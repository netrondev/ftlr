# ftlr

**A Rust compiler for short build times.** It takes the place of rustc while you develop: the same packages, the same
cargo commands, a fraction of the wait.

    cargo ftlr build
    cargo ftlr run
    cargo ftlr test

| Seconds, on 8 cores | `cargo build` | `cargo build --release` | `cargo ftlr build` |
|---|--:|--:|--:|
| **ripgrep**, from nothing | 3.4 | 7.0 | **1.9** |
| after a change | 0.3 | 2.2 | 0.4 |
| **starship**, from nothing | 22.6 | 110 | **9.3** |
| after a change of `main.rs` | 0.5 | 90 | 1.1 |
| after a change of a module in its library | 2.0 | | 3.5 |

ftlr optimizes, so the fair comparison is with `--release`: it is 3.6 to 12 times as fast for ripgrep and starship from nothing. It is also 2
times as fast as a debug build from nothing, whose programs are far slower. After a small change, rustc's
incremental debug build is still the fastest. On one core ripgrep takes 4.2 s from nothing, and 39.3 s with
`--release` ([how this was measured](tools/README.md)).

ftlr compiles a program together with everything that it uses, the standard library included, in one process
and straight to machine code. It has its own front end, written for this, and a back end that began as a Rust port of
[FTLC](https://github.com/rysana-os/ftlc), the fast C and C++ compiler. [How it works](docs/how-it-works.md) tells
more about it.

> **ftlr is experimental, and it does not replace rustc.** It has no borrow checker, so it accepts programs that rustc
> refuses. Use it to build, run and test while you work, let `cargo check` find mistakes, and make what you give to
> others with `cargo build --release`.

## Install

You need Linux on x86-64, a C compiler (`cc`), `curl`, and Rust 1.101 or later from [rustup](https://rustup.rs).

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

When you change a crate for the first time, ftlr notes that and prepares the next build in the background: everything but
that crate and those that use it. From then on a build takes only as long as they need. This is for the `dev`
and `test` profiles, takes 1 to 4 GB in `target/ftlr` for each program, and stops at four programs. `cargo ftlr clean`
removes it. It needs 4 GB of free memory and 10 GB of free disk; programs that take more memory than that to compile
go without.

The very first change after a clean build does not profit yet: ripgrep needs 1.5 s then, and 0.4 s from the second
change on.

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
| 45 programs from crates.io | 44 build and start |
| rustc's own run-pass tests | 2,410 of 2,452 pass |
| a CAD program with more than 800 crates and 490,000 functions | works; it compiles from nothing in 2 min 46 s |
| ftlr | compiles itself |

## What does not

- **Mistakes are not reported reliably.** There is no borrow checker and no check of lifetimes, visibility or unsafe code,
  and there are no warnings. When something does not compile, `cargo check` has the better message.
- **Only Linux on x86-64**, and no other targets.
- **No debug information.** Backtraces have the names of functions, but debuggers and profilers cannot show lines.
- **Documentation tests** are not run (`cargo test --doc` still works).
- `f16` and `f128`, coroutines and some other unstable features are missing, and so is the calling convention of Windows (`extern "win64"`).
- **Very large programs are compiled again as a whole after each change.** For others ftlr keeps a build and goes on from
  it, see [After a change](#after-a-change).
- Tests that depend on the optimizer of rustc fail, such as the proofs of the crate `no-panic`, and so do those that compare
  error messages of the compiler (`trybuild`).

It takes memory: compiling ripgrep needs 0.6 GB, starship 1.8 GB, and the CAD program 10 GB.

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
