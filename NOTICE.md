# Notices

ftlr is licensed under either of the [Apache License 2.0](LICENSE-APACHE) or the
[MIT license](LICENSE-MIT), at your option.

## FTLC

ftlr would not exist without **[FTLC](https://github.com/rysana-os/ftlc)**, the very fast C and C++
compiler by Rysana, Inc. Its idea is the base of ftlr: a whole program goes through one process at once, from
source to machine code, in simple data structures. These parts of ftlr are ports of FTLC's code, or
derive from it:

- the design of the intermediate representation (`crates/ftl-ir`),
- the register allocator, the x86-64 instruction encoder and the calling sequence (`crates/ftl-x64`),
- passes of the optimizer (`crates/ftl-opt`), among them the vectorizer, unrolling, if-conversion and
  jump threading.

FTLC is a trademark or product name of its owner. ftlr is an independent project: it is not made, checked
or endorsed by Rysana, Inc. Nothing of FTLC's runtime library is part of ftlr.

FTLC's license:

```text
MIT License

Copyright (c) 2026 Rysana, Inc.

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.

Runtime exception: programs compiled by FTLC, including the parts of its
runtime and library that end up in them, carry no notice or other condition
of this license.
```

## Rust

ftlr does not contain code of [Rust](https://github.com/rust-lang/rust). It downloads the source of the standard
library from the Rust project when it is first needed (the component `rust-src` of one nightly version), and compiles the
parts that a program uses into it, as rustc does. The standard library is licensed under Apache 2.0 or MIT.
