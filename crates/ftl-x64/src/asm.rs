//! Instruction encoding.

use crate::{Code, Reloc, RelocKind, Target};
use ftl_ir::Ty;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Reg(pub u8);
pub const RAX: Reg = Reg(0);
pub const RCX: Reg = Reg(1);
pub const RDX: Reg = Reg(2);
pub const RSP: Reg = Reg(4);
pub const RBP: Reg = Reg(5);
pub const RSI: Reg = Reg(6);
pub const RDI: Reg = Reg(7);
pub const R8: Reg = Reg(8);
pub const R9: Reg = Reg(9);
pub const R11: Reg = Reg(11);

#[derive(Clone, Copy, PartialEq)]
pub enum Rm {
    R(Reg),
    /// Base register and displacement.
    M(Reg, i32),
    /// Base, index shifted left by up to 3, and displacement.
    X(Reg, Reg, u8, i32),
    /// Something behind the code of the function. Not for instructions that end in an immediate.
    C(Label),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Label(u32);

/// Condition codes, as encoded in `jcc`, `setcc` and `cmovcc`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum Cc {
    O = 0,
    No = 1,
    B = 2,
    Ae = 3,
    E = 4,
    Ne = 5,
    Be = 6,
    A = 7,
    S = 8,
    Ns = 9,
    P = 10,
    Np = 11,
    L = 12,
    Ge = 13,
    Le = 14,
    G = 15,
}

impl Cc {
    pub fn not(self) -> Cc {
        use Cc::*;
        match self {
            O => No,
            No => O,
            B => Ae,
            Ae => B,
            E => Ne,
            Ne => E,
            Be => A,
            A => Be,
            S => Ns,
            Ns => S,
            P => Np,
            Np => P,
            L => Ge,
            Ge => L,
            Le => G,
            G => Le,
        }
    }
    /// The condition after exchanging the operands of an integer comparison.
    pub fn swapped(self) -> Cc {
        use Cc::*;
        match self {
            B => A,
            A => B,
            Ae => Be,
            Be => Ae,
            L => G,
            G => L,
            Le => Ge,
            Ge => Le,
            c => c,
        }
    }
}

#[derive(Default)]
pub struct Asm {
    pub code: Code,
    labels: Vec<Option<u32>>,
    jumps: Vec<(u32, Label)>,
}

impl Asm {
    pub fn bytes(&mut self, b: &[u8]) {
        self.code.bytes.extend_from_slice(b);
    }
    fn imm32(&mut self, v: i32) {
        self.bytes(&v.to_le_bytes());
    }

    /// `[prefix] [rex] opcode modrm`. `byte` marks byte-register operands, which need a REX
    /// prefix to name sil, dil and so on.
    pub fn op(&mut self, prefix: Option<u8>, w: bool, opcode: &[u8], reg: u8, rm: Rm, byte: bool) {
        self.code.bytes.extend(prefix);
        let (base, index) = match rm {
            Rm::R(r) | Rm::M(r, _) => (r.0, 0),
            Rm::X(b, i, ..) => (b.0, i.0),
            Rm::C(_) => (0, 0),
        };
        let rex = 0x40 | (w as u8) << 3 | (reg >> 3) << 2 | (index >> 3) << 1 | base >> 3;
        if rex != 0x40 || (byte && (reg >= 4 || matches!(rm, Rm::R(r) if r.0 >= 4))) {
            self.bytes(&[rex]);
        }
        self.bytes(opcode);
        self.modrm(reg, rm);
    }
    fn modrm(&mut self, reg: u8, rm: Rm) {
        let reg = (reg & 7) << 3;
        match rm {
            Rm::R(r) => self.bytes(&[0xc0 | reg | r.0 & 7]),
            Rm::C(l) => {
                self.bytes(&[reg | 5]);
                self.jump_to(l);
            }
            Rm::M(b, disp) | Rm::X(b, _, _, disp) => {
                let short = i8::try_from(disp);
                let low = b.0 & 7;
                // rbp and r13 cannot go without a displacement.
                let mode = if disp == 0 && low != 5 {
                    0
                } else if short.is_ok() {
                    0x40
                } else {
                    0x80
                };
                match rm {
                    Rm::X(_, i, scale, _) => self.bytes(&[mode | reg | 4, scale << 6 | (i.0 & 7) << 3 | low]),
                    _ if low == 4 => self.bytes(&[mode | reg | 4, 0x24]),
                    _ => self.bytes(&[mode | reg | low]),
                }
                match short {
                    _ if mode == 0 => {}
                    Ok(d) => self.bytes(&[d as u8]),
                    Err(_) => self.imm32(disp),
                }
            }
        }
    }

    /// A VEX-encoded instruction; `wide` for 32 bytes. `v` is the extra operand, 0 if unused.
    #[allow(clippy::too_many_arguments)]
    pub fn vex(&mut self, wide: bool, prefix: u8, map: u8, w: bool, opcode: u8, reg: u8, v: u8, rm: Rm) {
        let (base, index) = match rm {
            Rm::R(r) | Rm::M(r, _) => (r.0, 0),
            Rm::X(b, i, ..) => (b.0, i.0),
            Rm::C(_) => (0, 0),
        };
        let pp = match prefix {
            0x66 => 1,
            0xf3 => 2,
            0xf2 => 3,
            _ => 0,
        };
        let high = |r: u8, bit: u8| if r < 8 { 1 << bit } else { 0 };
        let last = (!v & 15) << 3 | (wide as u8) << 2 | pp;
        if map == 1 && !w && base < 8 && index < 8 {
            self.bytes(&[0xc5, high(reg, 7) | last]);
        } else {
            self.bytes(&[0xc4, high(reg, 7) | high(index, 6) | high(base, 5) | map, (w as u8) << 7 | last]);
        }
        self.bytes(&[opcode]);
        self.modrm(reg, rm);
    }
    /// The SSE form of a vector instruction.
    pub fn sse_op(&mut self, prefix: u8, map: u8, w: bool, opcode: u8, reg: u8, rm: Rm) {
        let codes: &[u8] = match map {
            1 => &[0x0f, opcode],
            2 => &[0x0f, 0x38, opcode],
            _ => &[0x0f, 0x3a, opcode],
        };
        self.op((prefix != 0).then_some(prefix), w, codes, reg, rm, false);
    }

    /// An integer instruction whose opcode is `o` for 16 to 64 bits and `o - 1` for bytes.
    pub fn sized(&mut self, ty: Ty, o: u8, reg: u8, rm: Rm) {
        let prefix = (ty.size() == 2).then_some(0x66);
        self.op(prefix, ty.size() == 8, &[o - (ty.size() == 1) as u8], reg, rm, ty.size() == 1);
    }
    /// The same for a two-byte `0f` opcode, after a `lock` prefix.
    pub fn locked(&mut self, ty: Ty, o: u8, reg: Reg, ptr: Reg) {
        self.bytes(&[0xf0]);
        let prefix = (ty.size() == 2).then_some(0x66);
        let opcode = [0x0f, o - (ty.size() == 1) as u8];
        self.op(prefix, ty.size() == 8, &opcode, reg.0, Rm::M(ptr, 0), ty.size() == 1);
    }

    pub fn mov(&mut self, to: Reg, from: Reg) {
        if to != from {
            self.op(None, true, &[0x89], from.0, Rm::R(to), false);
        }
    }
    pub fn mov_imm(&mut self, to: Reg, v: u64) {
        if v <= u32::MAX as u64 {
            if to.0 >= 8 {
                self.bytes(&[0x41]);
            }
            self.bytes(&[0xb8 | to.0 & 7]);
            self.imm32(v as u32 as i32);
        } else if v as i64 == v as i32 as i64 {
            self.op(None, true, &[0xc7], 0, Rm::R(to), false);
            self.imm32(v as i32);
        } else {
            self.bytes(&[0x48 | to.0 >> 3, 0xb8 | to.0 & 7]);
            self.bytes(&v.to_le_bytes());
        }
    }
    pub fn load64(&mut self, to: Reg, base: Reg, disp: i32) {
        self.op(None, true, &[0x8b], to.0, Rm::M(base, disp), false);
    }
    pub fn store64(&mut self, base: Reg, disp: i32, from: Reg) {
        self.op(None, true, &[0x89], from.0, Rm::M(base, disp), false);
    }
    pub fn lea(&mut self, to: Reg, m: Rm) {
        self.op(None, true, &[0x8d], to.0, m, false);
    }
    pub fn zext(&mut self, from: Ty, to: Reg, rm: Rm) {
        match from.size() {
            1 => self.op(None, false, &[0x0f, 0xb6], to.0, rm, true),
            2 => self.op(None, false, &[0x0f, 0xb7], to.0, rm, false),
            n => self.op(None, n == 8, &[0x8b], to.0, rm, false),
        }
    }
    pub fn sext(&mut self, from: Ty, to: Reg, rm: Rm) {
        match from.size() {
            1 => self.op(None, true, &[0x0f, 0xbe], to.0, rm, true),
            2 => self.op(None, true, &[0x0f, 0xbf], to.0, rm, false),
            4 => self.op(None, true, &[0x63], to.0, rm, false),
            _ => self.op(None, true, &[0x8b], to.0, rm, false),
        }
    }
    /// `op r, imm32` of the 81 group: 0 add, 1 or, 4 and, 5 sub, 6 xor, 7 cmp.
    pub fn alu_imm(&mut self, w: bool, ext: u8, r: Reg, v: i32) {
        self.alu_rm_imm(if w { Ty::I64 } else { Ty::I32 }, ext, Rm::R(r), v);
    }
    /// The same on a register or memory operand of any size.
    pub fn alu_rm_imm(&mut self, ty: Ty, ext: u8, rm: Rm, v: i32) {
        let short = ty == Ty::I8 || i8::try_from(v).is_ok();
        let prefix = (ty == Ty::I16).then_some(0x66);
        let o = if ty == Ty::I8 {
            0x80
        } else if short {
            0x83
        } else {
            0x81
        };
        self.op(prefix, ty == Ty::I64, &[o], ext, rm, ty == Ty::I8);
        self.imm(if short { Ty::I8 } else { ty }, v);
    }
    /// `mov` of an immediate, sign-extended to 64 bits, to memory.
    pub fn store_imm(&mut self, ty: Ty, rm: Rm, v: i32) {
        self.sized(ty, 0xc7, 0, rm);
        self.imm(ty, v);
    }
    fn imm(&mut self, ty: Ty, v: i32) {
        self.bytes(&v.to_le_bytes()[..ty.size().min(4) as usize]);
    }
    pub fn imul_imm(&mut self, w: bool, to: Reg, rm: Rm, v: i32) {
        let short = i8::try_from(v).is_ok();
        self.op(None, w, &[if short { 0x6b } else { 0x69 }], to.0, rm, false);
        self.imm(if short { Ty::I8 } else { Ty::I32 }, v);
    }
    /// `shl`, `shr` or `sar` by a constant: 4, 5, 7.
    pub fn shift_imm(&mut self, w: bool, ext: u8, r: Reg, n: u8) {
        self.op(None, w, &[0xc1], ext, Rm::R(r), false);
        self.bytes(&[n]);
    }
    pub fn setcc(&mut self, c: Cc, r: Reg) {
        self.op(None, false, &[0x0f, 0x90 | c as u8], 0, Rm::R(r), true);
    }
    pub fn cmov(&mut self, c: Cc, to: Reg, from: Rm) {
        self.op(None, true, &[0x0f, 0x40 | c as u8], to.0, from, false);
    }
    pub fn test8(&mut self, r: Reg) {
        self.op(None, false, &[0x84], r.0, Rm::R(r), true);
    }

    pub fn movq_to_x(&mut self, x: u8, r: Reg) {
        self.op(Some(0x66), true, &[0x0f, 0x6e], x, Rm::R(r), false);
    }
    pub fn movq_from_x(&mut self, r: Reg, x: u8) {
        self.op(Some(0x66), true, &[0x0f, 0x7e], x, Rm::R(r), false);
    }
    /// A scalar SSE instruction on `ty`: `xmm[to] op= xmm[from]`.
    pub fn sse(&mut self, ty: Ty, o: u8, to: u8, from: Rm) {
        let prefix = if ty == Ty::F64 { 0xf2 } else { 0xf3 };
        self.op(Some(prefix), false, &[0x0f, o], to, from, false);
    }
    /// `cvtsi2sd` leaves the rest of the register as it is: it is cleared first, not to wait for it.
    pub fn int_to_float(&mut self, ty: Ty, wide: bool, to: u8, from: Reg) {
        self.op(None, false, &[0x0f, 0x57], to, Rm::R(Reg(to)), false);
        self.op(Some(if ty == Ty::F64 { 0xf2 } else { 0xf3 }), wide, &[0x0f, 0x2a], to, Rm::R(from), false);
    }
    /// `cvttsd2si`. What does not fit gives the smallest number.
    pub fn float_to_int(&mut self, ty: Ty, wide: bool, to: Reg, from: u8) {
        self.op(Some(if ty == Ty::F64 { 0xf2 } else { 0xf3 }), wide, &[0x0f, 0x2c], to.0, Rm::R(Reg(from)), false);
    }
    pub fn ucomis(&mut self, ty: Ty, a: u8, b: Rm) {
        self.op((ty == Ty::F64).then_some(0x66), false, &[0x0f, 0x2e], a, b, false);
    }

    /// 8-byte moves between memory and a vector register.
    pub fn movq_load(&mut self, x: u8, m: Rm) {
        self.op(Some(0xf3), false, &[0x0f, 0x7e], x, m, false);
    }
    pub fn movq_store(&mut self, m: Rm, x: u8) {
        self.op(Some(0x66), false, &[0x0f, 0xd6], x, m, false);
    }
    pub fn movaps(&mut self, to: u8, from: u8) {
        if to != from {
            self.op(None, false, &[0x0f, 0x28], to, Rm::R(Reg(from)), false);
        }
    }

    /// Unaligned 16-byte moves.
    pub fn movups_load(&mut self, x: u8, m: Rm) {
        self.op(None, false, &[0x0f, 0x10], x, m, false);
    }
    pub fn movups_store(&mut self, m: Rm, x: u8) {
        self.op(None, false, &[0x0f, 0x11], x, m, false);
    }

    fn reloc(&mut self, kind: RelocKind, target: Target) {
        let at = self.code.bytes.len() as u32;
        self.code.relocs.push(Reloc { at, kind, target });
        self.imm32(0);
    }
    pub fn call(&mut self, t: Target) {
        self.bytes(&[0xe8]);
        self.reloc(RelocKind::Call, t);
    }
    pub fn addr(&mut self, r: Reg, t: Target, local: bool) {
        self.bytes(&[0x48 | (r.0 >> 3) << 2, if local { 0x8d } else { 0x8b }, (r.0 & 7) << 3 | 5]);
        self.reloc(if local { RelocKind::Pc32 } else { RelocKind::Got }, t);
    }

    /// Leaves the address of a thread-local in rax. The linker recognizes and shortens exactly
    /// this sequence.
    pub fn tls_addr(&mut self, t: Target) {
        self.bytes(&[0x66, 0x48, 0x8d, 0x3d]);
        self.reloc(RelocKind::TlsGd, t);
        self.bytes(&[0x66, 0x66, 0x48, 0xe8]);
        self.reloc(RelocKind::Call, Target::Lib("__tls_get_addr"));
    }

    pub fn label(&mut self) -> Label {
        self.labels.push(None);
        Label(self.labels.len() as u32 - 1)
    }
    /// Where a label is that was passed.
    pub fn at(&self, l: Label) -> u32 {
        self.labels[l.0 as usize].expect("unbound label")
    }
    pub fn bind(&mut self, l: Label) {
        self.labels[l.0 as usize] = Some(self.code.bytes.len() as u32);
    }
    /// Displacement of a two-byte jump to a label already passed, if it reaches.
    fn near(&self, l: Label) -> Option<u8> {
        let to = self.labels[l.0 as usize]? as i64;
        i8::try_from(to - (self.code.bytes.len() as i64 + 2)).ok().map(|d| d as u8)
    }
    pub fn jmp(&mut self, l: Label) {
        if let Some(d) = self.near(l) {
            return self.bytes(&[0xeb, d]);
        }
        self.bytes(&[0xe9]);
        self.jump_to(l);
    }
    pub fn jcc(&mut self, c: Cc, l: Label) {
        if let Some(d) = self.near(l) {
            return self.bytes(&[0x70 | c as u8, d]);
        }
        self.bytes(&[0x0f, 0x80 | c as u8]);
        self.jump_to(l);
    }
    /// How far it is to a label, from behind these 4 bytes.
    fn jump_to(&mut self, l: Label) {
        self.jumps.push((self.code.bytes.len() as u32, l));
        self.imm32(0);
    }
    /// Eight bytes each behind the code.
    pub fn words(&mut self, words: &[(u64, Label)]) {
        while !words.is_empty() && !self.code.bytes.len().is_multiple_of(8) {
            self.bytes(&[0xcc]);
        }
        for &(k, l) in words {
            self.bind(l);
            self.bytes(&k.to_le_bytes());
        }
    }
    pub fn finish(mut self) -> Code {
        for (at, l) in self.jumps {
            let to = self.labels[l.0 as usize].expect("unbound label");
            let rel = to.wrapping_sub(at + 4);
            self.code.bytes[at as usize..at as usize + 4].copy_from_slice(&rel.to_le_bytes());
        }
        self.code
    }
}
