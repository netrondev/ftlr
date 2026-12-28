//! x86-64 machine code for `ftl-ir`, written as relocatable ELF objects.

mod asm;
mod codegen;
mod elf;
mod flow;
mod plan;
mod regalloc;
mod unwind;

pub use codegen::compile_function;
pub use elf::{Names, Parts, Place, Wanted, compile_all, is_apart, places, write_object, write_program};

use ftl_ir::Sym;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Target {
    Sym(Sym),
    /// A C library function that code generation itself needs.
    Lib(&'static str),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RelocKind {
    Call,
    Pc32,
    Got,
    TlsGd,
}

#[derive(Clone, Copy, Debug)]
pub struct Reloc {
    pub at: u32,
    pub kind: RelocKind,
    pub target: Target,
}

#[derive(Clone, Debug, Default)]
pub struct Code {
    pub bytes: Vec<u8>,
    pub relocs: Vec<Reloc>,
    /// The registers of the caller that it keeps, by the hardware's number, and how far below the
    /// caller's stack in units of 8 bytes.
    pub saved: Vec<(u8, u8)>,
    /// Where a panic goes on: each part of the code ends here, and has this block, if not 0, which
    /// may end the panic. Empty if there are no such blocks.
    pub pads: Vec<(u32, u32, bool)>,
}
