//! The x86 instructions behind the functions with names of LLVM. Each becomes machine code that
//! loads its operands from memory, so that the rest of the compiler need not know about it.

use ftl_ir::{Op, Ty as I, Value as V, VecOp};
use ftl_types::ty::Ty;

use crate::body::{F, Val};

/// What an instruction does with its operands.
#[derive(Clone, Copy, PartialEq)]
enum Shape {
    /// `a = op(a, b)`
    Two,
    /// `op(a)`
    One,
    /// `op(b, a)`, the index first
    Swapped,
    /// The source is where the result usually is.
    Store,
    /// `op(a, b)` with the third in `xmm0`
    Third,
    /// Compares, and the result is this condition.
    Flags(u8),
    /// `Flags` with the operands swapped.
    Less(u8),
    /// Equal (true) or not, where NaN is neither.
    Equal(bool),
    /// The result is in `eax`.
    Integer,
}
use Shape::*;

struct Code {
    prefix: u8,
    map: u8,
    op: u8,
    /// `W` of the encoding.
    wide: bool,
    /// There is only the encoding of AVX.
    vex: bool,
    shape: Shape,
}

fn code(name: &str) -> Option<Code> {
    let short = name.strip_suffix(".128").or_else(|| name.strip_suffix(".256")).unwrap_or(name);
    let (set, rest) = short.split_once('.').unwrap_or(("", short));
    let c = |prefix, map, op, shape| Some(Code { prefix, map, op, wide: false, vex: false, shape });
    let v = |op, wide, shape| Some(Code { prefix: 0x66, map: 2, op, wide, vex: true, shape });
    let scalar = |r: &str| match r.rsplit_once('.').map(|r| r.1) {
        Some("ps") => 0,
        Some("ss") => 0xf3,
        Some("sd") => 0xf2,
        _ => 0x66,
    };
    match (set, rest) {
        ("sse2" | "avx2", "packsswb") => c(0x66, 1, 0x63, Two),
        ("sse2" | "avx2", "packssdw") => c(0x66, 1, 0x6b, Two),
        ("sse2" | "avx2", "packuswb") => c(0x66, 1, 0x67, Two),
        ("sse41" | "avx2", "packusdw") => c(0x66, 2, 0x2b, Two),
        ("sse2" | "avx2", "pavg.b") => c(0x66, 1, 0xe0, Two),
        ("sse2" | "avx2", "pavg.w") => c(0x66, 1, 0xe3, Two),
        ("sse2" | "avx2", "pmadd.wd") => c(0x66, 1, 0xf5, Two),
        ("ssse3" | "avx2", "pmadd.ub.sw") => c(0x66, 2, 0x04, Two),
        ("ssse3" | "avx2", "pmul.hr.sw") => c(0x66, 2, 0x0b, Two),
        ("sse2" | "avx2", "pmulhu.w") => c(0x66, 1, 0xe4, Two),
        ("sse2" | "avx2", "pmulh.w") => c(0x66, 1, 0xe5, Two),
        ("sse2" | "avx2", "psad.bw") => c(0x66, 1, 0xf6, Two),
        ("ssse3" | "avx2", "pshuf.b") => c(0x66, 2, 0x00, Two),
        ("ssse3" | "avx2", "psign.b") => c(0x66, 2, 0x08, Two),
        ("ssse3" | "avx2", "psign.w") => c(0x66, 2, 0x09, Two),
        ("ssse3" | "avx2", "psign.d") => c(0x66, 2, 0x0a, Two),
        ("sse2" | "avx2", "psll.w") => c(0x66, 1, 0xf1, Two),
        ("sse2" | "avx2", "psll.d") => c(0x66, 1, 0xf2, Two),
        ("sse2" | "avx2", "psll.q") => c(0x66, 1, 0xf3, Two),
        ("sse2" | "avx2", "psra.w") => c(0x66, 1, 0xe1, Two),
        ("sse2" | "avx2", "psra.d") => c(0x66, 1, 0xe2, Two),
        ("sse2" | "avx2", "psrl.w") => c(0x66, 1, 0xd1, Two),
        ("sse2" | "avx2", "psrl.d") => c(0x66, 1, 0xd2, Two),
        ("sse2" | "avx2", "psrl.q") => c(0x66, 1, 0xd3, Two),
        ("sse41" | "avx2", "mpsadbw") => c(0x66, 3, 0x42, Two),
        ("avx2", "permd") => v(0x36, false, Swapped),
        ("avx2", "permps") => v(0x16, false, Swapped),
        ("avx2", "psllv.d") => v(0x47, false, Two),
        ("avx2", "psllv.q") => v(0x47, true, Two),
        ("avx2", "psrlv.d") => v(0x45, false, Two),
        ("avx2", "psrlv.q") => v(0x45, true, Two),
        ("avx2", "psrav.d") => v(0x46, false, Two),
        ("avx", "vpermilvar.ps") => v(0x0c, false, Two),
        ("avx", "vpermilvar.pd") => v(0x0d, false, Two),
        ("sse" | "sse2" | "avx", "cmp.ps" | "cmp.pd" | "cmp.ss" | "cmp.sd") => c(scalar(rest), 1, 0xc2, Two),
        ("sse" | "sse2" | "avx", "max.ps" | "max.pd" | "max.ss" | "max.sd") => c(scalar(rest), 1, 0x5f, Two),
        ("sse" | "sse2" | "avx", "min.ps" | "min.pd" | "min.ss" | "min.sd") => c(scalar(rest), 1, 0x5d, Two),
        ("sse" | "avx", "rcp.ps" | "rcp.ss") => c(scalar(rest), 1, 0x53, One),
        ("sse" | "avx", "rsqrt.ps" | "rsqrt.ss") => c(scalar(rest), 1, 0x52, One),
        ("sse2", "cvtpd2dq") | ("avx", "cvt.pd2dq") => c(0xf2, 1, 0xe6, One),
        ("sse2", "cvttpd2dq") | ("avx", "cvtt.pd2dq") => c(0x66, 1, 0xe6, One),
        ("sse2", "cvtps2dq") | ("avx", "cvt.ps2dq") => c(0x66, 1, 0x5b, One),
        ("sse2", "cvttps2dq") | ("avx", "cvtt.ps2dq") => c(0xf3, 1, 0x5b, One),
        ("sse2", "cvtsd2ss") => c(0xf2, 1, 0x5a, Two),
        ("sse", "cvtss2si" | "cvtss2si64") => c(0xf3, 1, 0x2d, Integer),
        ("sse", "cvttss2si" | "cvttss2si64") => c(0xf3, 1, 0x2c, Integer),
        ("sse2", "cvtsd2si" | "cvtsd2si64") => c(0xf2, 1, 0x2d, Integer),
        ("sse2", "cvttsd2si" | "cvttsd2si64") => c(0xf2, 1, 0x2c, Integer),
        ("sse41" | "avx", "round.ps") => c(0x66, 3, 0x08, One),
        ("sse41" | "avx", "round.pd") => c(0x66, 3, 0x09, One),
        ("sse41", "round.ss") => c(0x66, 3, 0x0a, Two),
        ("sse41", "round.sd") => c(0x66, 3, 0x0b, Two),
        ("sse41" | "avx", "dpps" | "dp.ps") => c(0x66, 3, 0x40, Two),
        ("sse41", "dppd") => c(0x66, 3, 0x41, Two),
        ("sse41", "insertps") => c(0x66, 3, 0x21, Two),
        ("sse41", "phminposuw") => c(0x66, 2, 0x41, One),
        ("aesni", "aesenc") => c(0x66, 2, 0xdc, Two),
        ("aesni", "aesenclast") => c(0x66, 2, 0xdd, Two),
        ("aesni", "aesdec") => c(0x66, 2, 0xde, Two),
        ("aesni", "aesdeclast") => c(0x66, 2, 0xdf, Two),
        ("aesni", "aesimc") => c(0x66, 2, 0xdb, One),
        ("aesni", "aeskeygenassist") => c(0x66, 3, 0xdf, One),
        ("", "pclmulqdq") => c(0x66, 3, 0x44, Two),
        ("", "sha1nexte") => c(0, 2, 0xc8, Two),
        ("", "sha1msg1") => c(0, 2, 0xc9, Two),
        ("", "sha1msg2") => c(0, 2, 0xca, Two),
        ("", "sha1rnds4") => c(0, 3, 0xcc, Two),
        ("", "sha256rnds2") => c(0, 2, 0xcb, Third),
        ("", "sha256msg1") => c(0, 2, 0xcc, Two),
        ("", "sha256msg2") => c(0, 2, 0xcd, Two),
        ("", "vcvtps2ph") => Some(Code { prefix: 0x66, map: 3, op: 0x1d, wide: false, vex: true, shape: Store }),
        ("sse41", "ptestnzc") | ("avx", "ptestnzc") => c(0x66, 2, 0x17, Flags(0x97)),
        ("sse41", "ptestz") | ("avx", "ptestz") => c(0x66, 2, 0x17, Flags(0x94)),
        ("sse41", "ptestc") | ("avx", "ptestc") => c(0x66, 2, 0x17, Flags(0x92)),
        ("avx", "vtestnzc.ps") => v(0x0e, false, Flags(0x97)),
        ("avx", "vtestz.ps") => v(0x0e, false, Flags(0x94)),
        ("avx", "vtestc.ps") => v(0x0e, false, Flags(0x92)),
        ("avx", "vtestnzc.pd") => v(0x0f, false, Flags(0x97)),
        ("avx", "vtestz.pd") => v(0x0f, false, Flags(0x94)),
        ("avx", "vtestc.pd") => v(0x0f, false, Flags(0x92)),
        ("sse" | "sse2", _) => {
            let (kind, op) = rest.strip_prefix("ucomi").map(|r| (r, 0x2e)).or_else(|| Some((rest.strip_prefix("comi")?, 0x2f)))?;
            let (cond, of) = kind.split_once('.')?;
            let shape = match cond {
                "eq" => Equal(true),
                "neq" => Equal(false),
                "gt" => Flags(0x97),
                "ge" => Flags(0x93),
                "lt" => Less(0x97),
                "le" => Less(0x93),
                _ => return None,
            };
            c(if of == "ss" { 0 } else { 0x66 }, 1, op, shape)
        }
        _ => None,
    }
}

/// The registers that hold the addresses of the operands: `rsi`, `rdx`, `rcx`, `r8`, `r9`.
const AT: [u8; 5] = [6, 2, 1, 8, 9];

#[derive(Default)]
struct Asm(Vec<u8>);
impl Asm {
    /// One instruction on registers. The lower 3 bits of `rm` are enough, as none is above 7.
    fn op(&mut self, c: &Code, long: bool, wide: bool, reg: u8, first: u8, rm: u8) {
        let modrm = 0xc0 | reg << 3 | rm;
        if c.vex || long {
            let pp = [0, 0x66, 0xf3, 0xf2].iter().position(|&p| p == c.prefix).unwrap() as u8;
            self.0.extend([0xc4, 0xe0 | c.map, (wide as u8) << 7 | (!first & 15) << 3 | (long as u8) << 2 | pp, c.op, modrm]);
            return;
        }
        if c.prefix != 0 {
            self.0.push(c.prefix);
        }
        if wide {
            self.0.push(0x48);
        }
        self.0.push(0x0f);
        match c.map {
            2 => self.0.push(0x38),
            3 => self.0.push(0x3a),
            _ => {}
        }
        self.0.extend([c.op, modrm]);
    }
    /// An operand into a vector register.
    fn load(&mut self, reg: u8, k: usize, size: u64) {
        let at = AT[k];
        let modrm = reg << 3 | at & 7;
        match size {
            32 => self.0.extend([0xc4, if at > 7 { 0xc1 } else { 0xe1 }, 0x7c, 0x10, modrm]),
            _ => {
                match size {
                    4 => self.0.push(0x66),
                    8 => self.0.push(0xf3),
                    _ => {}
                }
                if at > 7 {
                    self.0.push(0x41);
                }
                self.0.extend([
                    0x0f,
                    if size == 4 {
                        0x6e
                    } else if size == 8 {
                        0x7e
                    } else {
                        0x10
                    },
                    modrm,
                ]);
            }
        }
    }
    /// An operand into a general register, with zeros above.
    fn load_int(&mut self, reg: u8, k: usize, size: u64) {
        let at = AT[k];
        self.0.push(0x40 | ((size == 8) as u8 * 8) | (at > 7) as u8);
        match size {
            1 => self.0.extend([0x0f, 0xb6]),
            2 => self.0.extend([0x0f, 0xb7]),
            _ => self.0.push(0x8b),
        }
        self.0.push(reg << 3 | at & 7);
    }
    /// The result from a vector register to where `rdi` points.
    fn store(&mut self, reg: u8, size: u64) {
        let modrm = reg << 3 | 7;
        match size {
            32 => self.0.extend([0xc5, 0xfc, 0x11, modrm]),
            4 => self.0.extend([0x66, 0x0f, 0x7e, modrm]),
            8 => self.0.extend([0x66, 0x0f, 0xd6, modrm]),
            _ => self.0.extend([0x0f, 0x11, modrm]),
        }
    }
    fn store_int(&mut self, reg: u8, size: u64) {
        match size {
            1 => self.0.extend([0x40, 0x88]),
            2 => self.0.extend([0x66, 0x89]),
            8 => self.0.extend([0x48, 0x89]),
            _ => self.0.push(0x89),
        }
        self.0.push(reg << 3 | 7);
    }
    /// A condition as 0 or 1.
    fn condition(&mut self, set: u8) {
        self.0.extend([0x0f, set, 0xc0, 0x0f, 0xb6, 0xc0]);
    }
}

impl F<'_, '_> {
    fn known_byte(&self, v: Val) -> Option<u8> {
        let Val::One(v) = v else { return None };
        if let Op::Const(c) = self.f.insts[v.idx()].op { Some(c as u8) } else { None }
    }
    /// One instruction whose operands and result are whole registers of 16 bytes.
    pub fn whole(&mut self, name: &str, vals: &[(Val, Ty)], t: Ty, out: V) -> Option<()> {
        let c = code(name)?;
        let n = match c.shape {
            One => 1,
            Two => 2,
            _ => return None,
        };
        if c.vex || c.wide || self.layout(t).size != 16 || vals.len() < n || vals[..n].iter().any(|v| self.layout(v.1).size != 16) {
            return None;
        }
        let mut code = VecOp::new(c.prefix, c.map, c.op);
        if c.map == 3 || c.op == 0xc2 && c.map == 1 {
            code = code.imm(self.known_byte(vals.last()?.0)?);
        }
        let mut from = vals[..n].iter().map(|v| self.in_memory(v.0, v.1)).collect::<Vec<_>>().into_iter().map(|p| self.load(p, I::V128)).collect::<Vec<_>>();
        // The other lanes of the result are those of the operand.
        if n == 1 && matches!(c.op, 0x51..=0x53) && c.prefix != 0 {
            from.push(from[0]);
        }
        let r = self.emit(Op::Vec { code, a: from[0], b: from.get(1).copied() }, I::V128);
        self.store(out, r);
        Some(())
    }
    /// The machine code for a function of LLVM; `None` if it is not one of those here.
    pub fn x86(&mut self, name: &str, vals: &[(Val, Ty)], t: Ty, out: V) -> Option<()> {
        let size: Vec<u64> = vals.iter().map(|v| self.layout(v.1).size).collect();
        let to = self.layout(t).size;
        let imm = vals.last().and_then(|v| self.known_byte(v.0));
        let mut a = Asm::default();
        let long = size.contains(&32) || to == 32;
        let mut vex = long;
        let general = |vex, prefix, map, op| Code { prefix, map, op, wide: false, vex, shape: Two };
        if let Some(c) = code(name) {
            vex |= c.vex;
            let third = c.shape == Third;
            a.load(third as u8, 0, size[0]);
            // The bytes that say what to do come last, where there are any.
            let two = vals.len() > 1 && !matches!(c.shape, One | Store | Integer);
            if two {
                a.load(1 + third as u8, 1, size[1]);
            }
            if third {
                a.load(0, 2, size[2]);
            }
            match c.shape {
                Two => a.op(&c, long, c.wide, 0, 0, 1),
                One | Store => a.op(&c, long, c.wide, 0, 0, 0),
                Swapped => a.op(&c, long, c.wide, 0, 1, 0),
                Third => a.op(&c, long, c.wide, 1, 0, 2),
                // Without a second source its field is empty.
                Flags(_) | Equal(_) => a.op(&c, long, false, 0, 0, 1),
                Less(_) => a.op(&c, long, false, 1, 0, 0),
                Integer => a.op(&c, long, to == 8, 0, 0, 0),
            }
            if vex {
                // `first` has to be 0 (written as ones) where the instruction has only one source.
                let none = matches!(c.shape, One | Store | Flags(_) | Less(_) | Equal(_) | Integer);
                debug_assert!(!none || a.0[a.0.len() - 3] & 0x78 == 0x78);
            }
            if c.map == 3 || c.op == 0xc2 && c.map == 1 {
                a.0.push(imm?);
            }
            match c.shape {
                Flags(set) | Less(set) => {
                    a.condition(set);
                    a.store_int(0, to);
                }
                Equal(yes) => {
                    // setnp al; sete cl; and al, cl, or setp al; setne cl; or al, cl
                    a.0.extend(if yes { [0x0f, 0x9b, 0xc0, 0x0f, 0x94, 0xc1, 0x20, 0xc8] } else { [0x0f, 0x9a, 0xc0, 0x0f, 0x95, 0xc1, 0x08, 0xc8] });
                    a.0.extend([0x0f, 0xb6, 0xc0]);
                    a.store_int(0, to);
                }
                Integer => a.store_int(0, to),
                Third => a.store(1, to),
                _ => a.store(0, to),
            }
        } else if let Some(bits) = name.strip_prefix("sse42.crc32.") {
            a.load_int(0, 0, size[0]);
            a.load_int(2, 1, size[1]);
            if bits == "32.16" {
                a.0.push(0x66);
            }
            a.op(&general(false, 0xf2, 2, if bits == "32.8" { 0xf0 } else { 0xf1 }), false, bits == "64.64", 0, 0, 2);
            a.store_int(0, to);
        } else if let Some(kind) = name.strip_prefix("bmi.") {
            a.load_int(0, 0, size[0]);
            a.load_int(2, 1, size[1]);
            let wide = to == 8;
            match kind.split('.').next()? {
                "bzhi" => a.op(&general(true, 0, 2, 0xf5), false, wide, 0, 2, 0),
                "bextr" => a.op(&general(true, 0, 2, 0xf7), false, wide, 0, 2, 0),
                "pdep" => a.op(&general(true, 0xf2, 2, 0xf5), false, wide, 0, 0, 2),
                "pext" => a.op(&general(true, 0xf3, 2, 0xf5), false, wide, 0, 0, 2),
                _ => return None,
            }
            a.store_int(0, to);
        } else if let Some(kind) = name.strip_prefix("sse42.pcmp") {
            let explicit = kind.starts_with("estr");
            let what = &kind[4..kind.len() - 3];
            a.load(0, 0, 16);
            if explicit {
                a.load(1, 2, 16);
                // The length of the first is where the address of the second operand was.
                a.load_int(0, 1, 4);
                a.load_int(2, 3, 4);
            } else {
                a.load(1, 1, 16);
            }
            let op = 0x60 | if explicit { 0 } else { 2 } | (what != "m") as u8;
            a.op(&general(false, 0x66, 3, op), false, false, 0, 0, 1);
            a.0.push(imm?);
            let set = match what {
                "m" => {
                    a.store(0, 16);
                    0
                }
                "i" => {
                    a.store_int(1, to);
                    0
                }
                "ia" => 0x97,
                "ic" => 0x92,
                "io" => 0x90,
                "is" => 0x98,
                "iz" => 0x94,
                _ => return None,
            };
            if set != 0 {
                a.condition(set);
                a.store_int(0, to);
            }
        } else {
            let kind = name.strip_prefix("avx2.gather.")?;
            vex = true;
            let index = kind.as_bytes()[0];
            let lane = kind[2..].trim_end_matches(".256");
            let l = kind.ends_with(".256");
            a.load(0, 0, size[0]);
            a.load(1, 2, size[2]);
            a.load(2, 3, size[3]);
            a.load_int(0, 1, 8);
            let op = 0x90 | (index == b'q') as u8 | if lane.starts_with('p') { 2 } else { 0 };
            let wide = matches!(lane, "q" | "pd");
            let scale = imm?.trailing_zeros() as u8;
            // op ymm0, [rax + ymm1 * scale], ymm2
            a.0.extend([0xc4, 0xe2, (wide as u8) << 7 | (!2 & 15) << 3 | (l as u8) << 2 | 1, op, 4, scale << 6 | 1 << 3]);
            a.store(0, to);
        }
        if vex {
            // vzeroupper
            a.0.extend([0xc5, 0xf8, 0x77]);
        }
        let mut ins = vec![(7, out)];
        for (k, &(v, t)) in vals.iter().enumerate().take(5) {
            if k + 1 == vals.len() && vals.len() > 4 {
                break;
            }
            ins.push((AT[k], self.in_memory(v, t)));
        }
        self.raw(&a.0, &ins, &[]);
        Some(())
    }
    /// `addcarry` and `subborrow`, which return the carry and the result.
    pub fn carry(&mut self, name: &str, vals: &[(Val, Ty)], t: Ty, out: V) -> Option<()> {
        let (kind, bits) = name.split_once('.')?;
        let op = match kind {
            "addcarry" => 0x11,
            "subborrow" => 0x19,
            _ => return None,
        };
        let one = |k: usize| if let Val::One(v) = vals[k].0 { Some(v) } else { None };
        let ins = [(0, one(0)?), (2, one(1)?), (1, one(2)?)];
        // add al, 255; adc or sbb rdx, rcx; setc al; movzx eax, al
        let mut code = vec![0x04, 0xff];
        if bits == "64" {
            code.push(0x48);
        }
        code.extend([op, 0xca, 0x0f, 0x92, 0xc0, 0x0f, 0xb6, 0xc0]);
        let r = self.raw(&code, &ins, &[0, 2]);
        let place = self.at_addr(out, t);
        for (k, v) in r.into_iter().enumerate() {
            let q = self.field(&place, k as u32);
            let i = if k == 0 {
                ftl_ir::Ty::I8
            } else if bits == "64" {
                ftl_ir::Ty::I64
            } else {
                ftl_ir::Ty::I32
            };
            let v = self.resize(v, i, false);
            self.store(q.addr, v);
        }
        Some(())
    }
}
