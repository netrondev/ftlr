# How ftlr works

This page is for people who want to change ftlr, or wonder where the speed comes from.

    cargo ftlr build
      └─ cargo, with cargo-ftlr in place of rustc
           ├─ a library      → a note of how to compile it, nothing more
           ├─ a program      → ftlr, with the notes of everything that it uses → one object file → cc
           └─ proc macros and build scripts are programs, too: cargo runs them as always

## Where the speed comes from

- **Nothing is compiled that the program does not use.** rustc compiles each crate by itself and cannot know what will
  be needed. ftlr looks at a whole program at once, starts with `main`, and makes a function when something calls it.
  Most of a dependency is never looked at beyond its names.
- **Generic code is compiled once per program**, not once per crate that uses it.
- **There is one intermediate representation** between types and machine code. rustc has several (HIR, THIR, MIR, LLVM
  IR, and LLVM's machine IR), each with conversions and checks.
- **Nothing is written in between.** There is no crate metadata to encode and decode, and only one or two object files to link.
- **The standard library is ready in memory.** The first run compiles what most programs use and writes the
  memory of the compiler to a file, *the image*. Every later run maps that file, copy on write, and goes on from there.
- **The data is simple.** Syntax trees and instructions are flat arrays with indices, and memory is hardly ever
  given back while the compiler runs.
- **Less is checked.** There is no borrow checker, and errors in a program are only found when they are in the way.
  This is a real part of the difference, so use `cargo check` next to ftlr.

What it costs: without a kept build, all programs that use a crate are compiled as a whole again when it changes.

## Kept builds

The memory of the compiler can be written to a file not only with the library in it, but with a whole program, too.
That is how ftlr builds quickly after a change (`kept.rs` in `cargo-ftlr`):

1. When a debug build has made all functions of a program, the compiler splits in two (`fork`). One half goes on and
   writes the object file as usual. The other one writes the memory to a file, an image, with a low priority and while
   nobody waits for it.
2. Next to the image is a list of the crates in it: a hash of each one's arguments, files and variables.
3. The next build compares that with what the crates are made of now. It starts from the image and compiles only crates
   that are different or new, and those that use them.
4. The object file of the first build stays, too. The linker gets it together with a small one that has only what is
   new: functions that the program did not need before, those of the changed crates, and what has to be written each
   time, such as statics with a section of their own.

The old version of a crate is still in the image. Nothing sees it any more: names and impls are only found in crates that a
crate uses, and those now are the new ones.

So a new dependency, or a function of a crate that nothing called before, costs only what is new, and an image also
serves other programs with the same crates, such as the tests of a package. There is a new image when the old one has
less in common with the program than it could have; it refers to the image of the library for whatever is the same there.

An image cannot be used if a crate changed that defines functions for others by their names (`#[no_mangle]`), as those
others have them already. Images are only made if there is memory for all of the program at once, and 10 GB of disk to
spare. Cargo decides whether there are kept builds at all: they are off for `--release` and with
`incremental = false`.

## The parts

| Crate | Task |
|---|---|
| `cargo-ftlr` | the command `cargo ftlr`, what cargo calls in place of rustc, and the compiler's `main` |
| `ftl-syntax` | lexer and parser, with a flat tree |
| `ftl-expand` | finds the files of crates, applies `cfg`, expands macros, runs the programs of proc macros |
| `ftl-resolve` | what each name means |
| `ftl-types` | type inference and the selection of impls; lifetimes are ignored. Some types depend on the values of constants, which it asks `ftl-lower` for |
| `ftl-lower` | from typed bodies to instructions: patterns, destructors, closures, futures, trait objects; evaluates constants |
| `ftl-ir` | the instructions, and a checker for them |
| `ftl-opt` | the optimizer: about 15 passes, most of them after FTLC's |
| `ftl-x64` | register allocation, x86-64 code and ELF objects |
| `ftl-alloc` | the memory of the compiler, and the image |
| `rustc_codegen_ftl` | a different use of the same back end: [a plugin for rustc](../crates/rustc_codegen_ftl/README.md) in place of LLVM |
| `rustc-names` | asks rustc for the types that it finds, to compare |

The upper parts are new; the lower ones (`ftl-ir`, `ftl-opt`, `ftl-x64`) began as a port of
[FTLC](https://github.com/rysana-os/ftlc)'s C++. They differ where Rust needs it: panics that destructors see,
functions with addresses, and objects that a normal linker takes.

**Proc macros** are compiled by ftlr as programs that talk to the compiler through a pipe, with a `proc_macro` of our
own (`tools/proc_macro`). They run in processes of their own, so one that crashes does not take the compiler along.

**Constants** are evaluated by an interpreter of the same instructions that become machine code.

**Panics** unwind. Each function that has something to destroy has one block for that, which is entered from every
call that may panic, and flags on the stack that say what there is to destroy.

**Closures** capture only the parts of variables that they use, as rustc does since the edition 2021. That is not only
about size: what a closure captures decides when it is destroyed.

**Futures** keep what lives across an `.await` in a struct, where values that are never needed at the same time share
their space (`spaces.rs` in `ftl-lower`).

**Threads.** Loading, names and types use one thread, with a second one that finishes the functions they make. The
rest of the optimizer and machine code use all cores.

## Tests

| | What |
|---|---|
| `cargo test` | unit tests; the programs in `tests/programs`, which must print the same with rustc and with ftlr; a library for C (`tests/foreign`); a package with tests of all kinds (`tests/tested`); and a workspace that changes step by step, for kept builds |
| `tools/ui.py` | rustc's own run-pass tests |
| `tools/drops.py` | random programs: are values destroyed in the right order, also if any step panics? |
| `tools/lengths.py` | random functions: does the optimizer decide comparisons correctly? |

With `FTL_VERIFY=1`, the instructions of every function are checked when it is made and after each pass.

## Variables for work on the compiler

`FTLR_KEEP=1` keeps what cargo gives to the compiler (`NAME.ftlr` next to the program), so that it can be run again alone:

    ftlr LIBRARY NAME.ftlr -HASH OUTPUT.o       # LIBRARY: the directory `library` in ~/.cache/ftlr/VERSION
    ftlr LIBRARY FILE.rs OUTPUT.o               # a program in one file; link it with `cc OUTPUT.o -lgcc_s -lm`

| | |
|---|---|
| `FTL_VERIFY=1` | checks the instructions after each pass |
| `FTL_DUMP=NAME`, `FTL_DUMP_OPT=NAME` | prints a function as it is made, and as it is after the optimizer |
| `FTL_NOOPT=1`, `FTL_QUICK=1` | without the optimizer, or only with its cheap passes |
| `FTL_THREADS=N` | how many threads one compilation uses |
| `FTL_MACRO_LOG=FILE` | lists the calls of proc macros with their times; with `FTL_MACRO_SHOW=TEXT` also the answers where this text was given |
| `FTL_TYPES=1` | says more in errors about types |
| `FTL_IMAGE=0` | does not use the image |
| `FTLR_WAIT=1` | builds end only when the next one can go on from them, and tell whether they went on from an image |
| `FTLR_TIMES=FILE` | adds how long the steps of a build took to a file |
| `FTL_PROGRESS=1` | tells what the compiler is doing, for very large programs |
