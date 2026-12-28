//! Functions as bytes. A program may have millions, of which a pass looks at one at a time.
//!
//! An instruction is a byte for the operation, one for the type, and its operands; values are
//! written as distances back from the instruction, which mostly fit one byte. Before them stand the
//! signature and the symbols that it refers to, whose places the instructions use.

use crate::*;

#[derive(Clone, Debug)]
pub struct Packed {
    pub inline: Inline,
    /// What the optimizer made of its size.
    pub size: u32,
    /// As in `Function`.
    pub lends: u32,
    /// The number of instructions.
    pub insts: u32,
    blocks: u32,
    bytes: Box<[u8]>,
}

struct Writer {
    out: Vec<u8>,
    /// The new number of each value; its distance is taken from `at`.
    number: Vec<u32>,
    at: u32,
    /// What it refers to, in the order of the first use: the symbol, the calls to it, and whether it
    /// is used in another way too.
    refs: Vec<(Sym, u32, bool)>,
    /// Their places, once there are many.
    places: std::collections::HashMap<Sym, usize>,
}

impl Writer {
    fn sym(&mut self, s: Sym, is_call: bool) {
        const FEW: usize = 16;
        let k = if self.refs.len() <= FEW { self.refs.iter().position(|r| r.0 == s) } else { self.places.get(&s).copied() };
        let k = k.unwrap_or_else(|| {
            self.refs.push((s, 0, false));
            let n = self.refs.len();
            if n == FEW + 1 {
                self.places.extend(self.refs.iter().enumerate().map(|(k, r)| (r.0, k)));
            } else if n > FEW {
                self.places.insert(s, n - 1);
            }
            n - 1
        });
        self.refs[k].1 += is_call as u32;
        self.refs[k].2 |= !is_call;
        self.num(k as u64);
    }
    fn byte(&mut self, b: u8) {
        self.out.push(b);
    }
    fn num(&mut self, mut n: u64) {
        while n >= 0x80 {
            self.out.push(n as u8 | 0x80);
            n >>= 7;
        }
        self.out.push(n as u8);
    }
    /// Values may come later, as in a phi.
    fn val(&mut self, v: Value) {
        let d = self.at.wrapping_sub(self.number[v.idx()]) as i32;
        self.num(((d << 1) ^ (d >> 31)) as u32 as u64);
    }
    fn ty(&mut self, t: Option<Ty>) {
        self.byte(t.map_or(0, |t| t as u8 + 1));
    }
    fn sig(&mut self, s: &Sig) {
        self.num(s.params.len() as u64);
        for p in &s.params {
            match *p {
                Param::Val(t) => self.byte(t as u8),
                Param::Lo128 => self.byte(16),
                Param::Hi128 => self.byte(17),
                Param::ByVal { size, align } => {
                    self.byte(18);
                    self.num(size as u64);
                    self.num(align as u64);
                }
            }
        }
        self.byte(s.rets.len() as u8);
        s.rets.iter().for_each(|&t| self.byte(t as u8));
    }
    fn vals(&mut self, all: &[Value]) {
        self.num(all.len() as u64);
        all.iter().for_each(|&v| self.val(v));
    }
    fn op(&mut self, op: &Op) {
        match op {
            Op::Vec { code: c, a, b } => {
                self.out.extend([
                    0,
                    c.prefix,
                    c.map,
                    c.op,
                    c.imm.is_some() as u8 | (c.ext.is_some() as u8) << 1 | (b.is_some() as u8) << 2,
                    c.imm.unwrap_or(0),
                    c.ext.unwrap_or(0),
                ]);
                self.val(*a);
                b.iter().for_each(|&b| self.val(b));
            }
            &Op::Const(k) => (self.byte(1), self.num(k)).0,
            Op::Undef => self.byte(2),
            &Op::Param(k) => (self.byte(3), self.num(k as u64)).0,
            &Op::Alloca { size, align } => {
                self.byte(4);
                self.num(size);
                self.num(align as u64);
            }
            &Op::SymAddr(s) => (self.byte(5), self.sym(s, false)).0,
            &Op::TlsAddr(s) => (self.byte(6), self.sym(s, false)).0,
            &Op::Load(p) => (self.byte(7), self.val(p)).0,
            &Op::AtomicLoad(p) => (self.byte(8), self.val(p)).0,
            &Op::Store { ptr, val } => (self.byte(9), self.val(ptr), self.val(val)).0,
            &Op::Bin(k, a, b) => (self.byte(10), self.byte(k as u8), self.val(a), self.val(b)).0,
            &Op::Un(k, a) => (self.byte(11), self.byte(k as u8), self.val(a)).0,
            &Op::Cmp(k, a, b) => (self.byte(12), self.byte(k as u8), self.val(a), self.val(b)).0,
            &Op::Conv(k, a) => (self.byte(13), self.byte(k as u8), self.val(a)).0,
            &Op::Ovf(k, a, b) => (self.byte(14), self.byte(k as u8), self.val(a), self.val(b)).0,
            &Op::Select { cond, t, f } => (self.byte(15), self.val(cond), self.val(t), self.val(f)).0,
            Op::Call { callee, sig, args, pad } => {
                match *callee {
                    Callee::Sym(s) => (self.byte(16), self.sym(s, true)).0,
                    Callee::Ptr(p) => (self.byte(17), self.val(p)).0,
                }
                self.sig(sig);
                self.vals(args);
                self.num(*pad as u64);
            }
            &Op::Hi(a) => (self.byte(18), self.val(a)).0,
            Op::Phi(inputs) => {
                self.byte(19);
                self.num(inputs.len() as u64);
                for &(b, v) in inputs {
                    self.num(b.0 as u64);
                    self.val(v);
                }
            }
            &Op::MemCopy { dst, src, len } => (self.byte(20), self.val(dst), self.val(src), self.val(len)).0,
            &Op::MemMove { dst, src, len } => (self.byte(21), self.val(dst), self.val(src), self.val(len)).0,
            &Op::MemSet { dst, byte, len } => (self.byte(22), self.val(dst), self.val(byte), self.val(len)).0,
            &Op::AtomicStore { ptr, val, fence } => (self.byte(23 + fence as u8), self.val(ptr), self.val(val)).0,
            &Op::AtomicRmw { op, ptr, val } => (self.byte(25), self.byte(op as u8), self.val(ptr), self.val(val)).0,
            &Op::CmpXchg { ptr, expected, new } => (self.byte(26), self.val(ptr), self.val(expected), self.val(new)).0,
            Op::Fence => self.byte(27),
            Op::Raw { code, ins, outs } => {
                self.byte(28);
                self.num(code.len() as u64);
                self.out.extend(code.iter());
                for all in [ins, outs] {
                    self.num(all.len() as u64);
                    for &(r, v) in all.iter() {
                        self.byte(r);
                        self.val(v);
                    }
                }
            }
            &Op::Mark { ptr, on } => (self.byte(29 + on as u8), self.val(ptr)).0,
            &Op::NonZero(p) => (self.byte(31), self.val(p)).0,
            Op::Gone(_) => unreachable!("a future that is not split"),
            Op::Caught => self.byte(32),
            Op::Trap => self.byte(33),
            &Op::Br(b) => (self.byte(34), self.num(b.0 as u64)).0,
            Op::Pads { body, pads } => {
                self.byte(35);
                self.num(body.0 as u64);
                self.num(pads.len() as u64);
                pads.iter().for_each(|p| self.num((p.0.0 as u64) << 1 | p.1 as u64));
            }
            &Op::Resume(v) => (self.byte(36), self.val(v)).0,
            &Op::CondBr { cond, t, f } => (self.byte(37), self.val(cond), self.num(t.0 as u64), self.num(f.0 as u64)).0,
            Op::Switch { on, cases, default } => {
                self.byte(38);
                self.val(*on);
                self.num(cases.len() as u64);
                for c in cases.iter() {
                    self.num(c.0);
                    self.num(c.1.0 as u64);
                }
                self.num(default.0 as u64);
            }
            Op::Ret(vals) => (self.byte(39), self.vals(vals)).0,
            Op::Unreachable => self.byte(40),
            Op::Suspend { vals, live, resume, drop } => {
                self.byte(41);
                self.vals(vals);
                self.vals(live);
                self.num(resume.0 as u64);
                self.num(drop.0 as u64);
            }
        }
    }
}

struct Reader<'a> {
    bytes: &'a [u8],
    p: usize,
    at: u32,
    syms: Vec<Sym>,
}

/// A value of an enum without data from its number.
macro_rules! from_number {
    ($($t:ident $last:ident),*) => {$(
        impl $t {
            fn from_number(k: u8) -> $t {
                assert!(k <= $t::$last as u8);
                // SAFETY: the enum is one byte, and all numbers up to that of its last variant are variants.
                unsafe { std::mem::transmute::<u8, $t>(k) }
            }
        }
    )*};
}
from_number!(Ty V256, Bin FDiv, Un FSqrt, Cmp FGe, Conv Bitcast, Ovf UMul, Rmw UMin);

impl Reader<'_> {
    #[inline]
    fn byte(&mut self) -> u8 {
        self.p += 1;
        self.bytes[self.p - 1]
    }
    #[inline]
    fn num(&mut self) -> u64 {
        let b = self.byte();
        if b < 0x80 {
            return b as u64;
        }
        let (mut n, mut shift) = (b as u64 & 0x7f, 7);
        loop {
            let b = self.byte();
            n |= (b as u64 & 0x7f) << shift;
            if b < 0x80 {
                return n;
            }
            shift += 7;
        }
    }
    fn short(&mut self) -> u32 {
        self.num() as u32
    }
    fn val(&mut self) -> Value {
        let d = self.num() as u32;
        Value(self.at.wrapping_sub((d >> 1) ^ (d & 1).wrapping_neg()))
    }
    fn sym(&mut self) -> Sym {
        let k = self.short();
        self.syms[k as usize]
    }
    fn block(&mut self) -> Block {
        Block(self.short())
    }
    fn vals(&mut self) -> Box<[Value]> {
        (0..self.num()).map(|_| self.val()).collect()
    }
    fn sig(&mut self) -> Sig {
        let params = (0..self.num())
            .map(|_| match self.byte() {
                16 => Param::Lo128,
                17 => Param::Hi128,
                18 => Param::ByVal { size: self.short(), align: self.short() },
                t => Param::Val(Ty::from_number(t)),
            })
            .collect();
        Sig { params, rets: (0..self.byte()).map(|_| Ty::from_number(self.byte())).collect() }
    }
    fn regs(&mut self) -> Box<[(u8, Value)]> {
        (0..self.num()).map(|_| (self.byte(), self.val())).collect()
    }
    fn op(&mut self) -> Op {
        match self.byte() {
            0 => {
                let [prefix, map, op, has, imm, ext] = std::array::from_fn(|_| self.byte());
                let code = VecOp { prefix, map, op, imm: (has & 1 != 0).then_some(imm), ext: (has & 2 != 0).then_some(ext) };
                Op::Vec { code, a: self.val(), b: (has & 4 != 0).then(|| self.val()) }
            }
            1 => Op::Const(self.num()),
            2 => Op::Undef,
            3 => Op::Param(self.short()),
            4 => Op::Alloca { size: self.num(), align: self.short() },
            5 => Op::SymAddr(self.sym()),
            6 => Op::TlsAddr(self.sym()),
            7 => Op::Load(self.val()),
            8 => Op::AtomicLoad(self.val()),
            9 => Op::Store { ptr: self.val(), val: self.val() },
            10 => Op::Bin(Bin::from_number(self.byte()), self.val(), self.val()),
            11 => Op::Un(Un::from_number(self.byte()), self.val()),
            12 => Op::Cmp(Cmp::from_number(self.byte()), self.val(), self.val()),
            13 => Op::Conv(Conv::from_number(self.byte()), self.val()),
            14 => Op::Ovf(Ovf::from_number(self.byte()), self.val(), self.val()),
            15 => Op::Select { cond: self.val(), t: self.val(), f: self.val() },
            k @ (16 | 17) => {
                let callee = if k == 16 { Callee::Sym(self.sym()) } else { Callee::Ptr(self.val()) };
                Op::Call { callee, sig: Box::new(self.sig()), args: self.vals(), pad: self.short() }
            }
            18 => Op::Hi(self.val()),
            19 => Op::Phi((0..self.num()).map(|_| (self.block(), self.val())).collect()),
            20 => Op::MemCopy { dst: self.val(), src: self.val(), len: self.val() },
            21 => Op::MemMove { dst: self.val(), src: self.val(), len: self.val() },
            22 => Op::MemSet { dst: self.val(), byte: self.val(), len: self.val() },
            k @ (23 | 24) => Op::AtomicStore { ptr: self.val(), val: self.val(), fence: k == 24 },
            25 => Op::AtomicRmw { op: Rmw::from_number(self.byte()), ptr: self.val(), val: self.val() },
            26 => Op::CmpXchg { ptr: self.val(), expected: self.val(), new: self.val() },
            27 => Op::Fence,
            28 => {
                let n = self.num() as usize;
                self.p += n;
                Op::Raw { code: self.bytes[self.p - n..self.p].into(), ins: self.regs(), outs: self.regs() }
            }
            k @ (29 | 30) => Op::Mark { ptr: self.val(), on: k == 30 },
            31 => Op::NonZero(self.val()),
            32 => Op::Caught,
            33 => Op::Trap,
            34 => Op::Br(self.block()),
            35 => {
                let body = self.block();
                let pad = |n: u64| (Block((n >> 1) as u32), n & 1 != 0);
                Op::Pads { body, pads: (0..self.num()).map(|_| pad(self.num())).collect() }
            }
            36 => Op::Resume(self.val()),
            37 => Op::CondBr { cond: self.val(), t: self.block(), f: self.block() },
            38 => {
                let on = self.val();
                let cases = (0..self.num()).map(|_| (self.num(), self.block())).collect();
                Op::Switch { on, cases, default: self.block() }
            }
            39 => Op::Ret(self.vals()),
            40 => Op::Unreachable,
            41 => Op::Suspend { vals: self.vals(), live: self.vals(), resume: self.block(), drop: self.block() },
            k => unreachable!("operation {k} in a packed function"),
        }
    }
}

/// Two hashes at once, which together are never the same by chance.
struct Mix(u64, u64);

impl Mix {
    fn word(&mut self, x: u64) {
        let fold = |a: u64, b: u64| {
            let p = a as u128 * b as u128;
            p as u64 ^ (p >> 64) as u64
        };
        self.0 = fold(self.0 ^ x ^ 0xa076_1d64_78bd_642f, 0xe703_7ed1_a0b4_28db).wrapping_add(self.1);
        self.1 = fold(self.1 ^ x.rotate_left(29) ^ 0x8ebc_6af0_9c88_c6e3, 0x5899_65cc_7537_4cc3) ^ x;
    }
    fn bytes(&mut self, all: &[u8]) {
        let (words, rest) = all.as_chunks::<8>();
        words.iter().for_each(|w| self.word(u64::from_le_bytes(*w)));
        let mut last = [0; 8];
        last[..rest.len()].copy_from_slice(rest);
        self.word(u64::from_le_bytes(last));
        self.word(all.len() as u64);
    }
}

impl Packed {
    /// Instructions that are in no block are left out.
    pub fn new(f: &Function, size: u32) -> Packed {
        let mut number = vec![u32::MAX; f.insts.len()];
        let mut n = 0;
        for &v in f.blocks.iter().flatten() {
            number[v.idx()] = n;
            n += 1;
        }
        let mut w = Writer { out: Vec::with_capacity(n as usize * 5), number, at: 0, refs: vec![], places: Default::default() };
        for b in &f.blocks {
            w.num(b.len() as u64);
            for &v in b {
                let i = f.inst(v);
                w.ty(i.ty);
                w.op(&i.op);
                w.at += 1;
            }
        }
        // The head comes last, as only now all is known.
        let code = std::mem::replace(&mut w.out, Vec::with_capacity(16 + 6 * w.refs.len()));
        w.sig(&f.sig);
        w.num(w.refs.len() as u64);
        for (s, calls, other) in std::mem::take(&mut w.refs) {
            w.num(s.0 as u64);
            w.num((calls as u64) << 1 | other as u64);
        }
        Packed { inline: f.inline, size, lends: f.lends, insts: n, blocks: f.blocks.len() as u32, bytes: [w.out, code].concat().into() }
    }
    fn reader(&self) -> Reader<'_> {
        Reader { bytes: &self.bytes, p: 0, at: 0, syms: vec![] }
    }
    pub fn has_sig(&self, s: &Sig) -> bool {
        self.reader().sig() == *s
    }
    /// What it refers to, once each: the symbol, the calls to it, and whether it is used in another
    /// way too.
    pub fn refs(&self) -> impl Iterator<Item = (Sym, u32, bool)> {
        let mut r = self.reader();
        r.sig();
        (0..r.num()).map(move |_| {
            let (s, n) = (r.short(), r.num());
            (Sym(s), (n >> 1) as u32, n & 1 != 0)
        })
    }
    /// The same for two functions with the same code, when what they refer to is the same after `to`.
    /// Each is itself a name for what it calls when it calls itself.
    pub fn key(&self, itself: Sym, to: impl Fn(Sym) -> Sym) -> u128 {
        let mut r = self.reader();
        r.sig();
        let mut mix = Mix(self.insts as u64 | (self.blocks as u64) << 32, self.bytes.len() as u64);
        mix.bytes(&self.bytes[..r.p]);
        mix.word(self.inline as u64);
        for _ in 0..r.num() {
            let s = Sym(r.short());
            let uses = r.num();
            mix.word(if s == itself { u32::MAX } else { to(s).0 } as u64 | (uses & 1) << 32);
        }
        mix.bytes(&self.bytes[r.p..]);
        (mix.0 as u128) << 64 | mix.1 as u128
    }
    pub fn unpack(&self) -> Function {
        self.unpack_with(|s| s)
    }
    /// The function with other symbols in place of those that it refers to.
    pub fn unpack_with(&self, to: impl Fn(Sym) -> Sym) -> Function {
        let mut r = self.reader();
        let sig = r.sig();
        for _ in 0..r.num() {
            let s = Sym(r.short());
            r.num();
            r.syms.push(to(s));
        }
        let mut insts = Vec::with_capacity(self.insts as usize);
        let blocks = (0..self.blocks)
            .map(|_| {
                let n = r.short();
                let from = r.at;
                for _ in 0..n {
                    let ty = match r.byte() {
                        0 => None,
                        t => Some(Ty::from_number(t - 1)),
                    };
                    insts.push(Inst { op: r.op(), ty });
                    r.at += 1;
                }
                (from..from + n).map(Value).collect()
            })
            .collect();
        Function { sig, inline: self.inline, lends: self.lends, insts, blocks }
    }
    pub fn len(&self) -> usize {
        self.bytes.len()
    }
    pub fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }
}

impl Data {
    /// The same for two pieces of data that are the same after `to`.
    pub fn key(&self, to: impl Fn(Sym) -> Sym) -> u128 {
        let mut mix = Mix(self.align as u64 | (self.relocs.len() as u64) << 32, self.bytes.len() as u64);
        mix.bytes(&self.bytes);
        for r in &self.relocs {
            mix.word(r.at);
            mix.word(to(r.sym).0 as u64);
            mix.word(r.addend as u64);
        }
        (mix.0 as u128) << 64 | mix.1 as u128
    }
}

impl Packed {
    /// The bytes of what it refers to.
    pub fn weight(&self) -> usize {
        self.bytes.len() + size_of::<Packed>()
    }
}
