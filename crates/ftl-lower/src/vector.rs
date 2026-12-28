//! Vector intrinsics on whole registers: a few instructions of SSE2, which every processor has,
//! for each 16 bytes. What is not here goes lane by lane through memory (see `simd`).

use ftl_ir::{Bin, Cmp, Conv, Def, Op, Ty as I, Value as V, VecOp};
use ftl_syntax::Kind as K;
use ftl_types::ty::*;

use crate::Abi;
use crate::body::{F, Val};

const P66: u8 = 0x66;
const fn op(o: u8) -> VecOp {
    VecOp::new(P66, 1, o)
}
/// A shift of lanes of `2 << k` bytes, or of all 16 bytes, by a constant.
const fn by(o: u8, ext: u8, n: u64) -> VecOp {
    VecOp { ext: Some(ext), ..op(o).imm(n as u8) }
}
const AND: VecOp = op(0xdb);
/// `!a & b`
const ANDN: VecOp = op(0xdf);
const OR: VecOp = op(0xeb);
const XOR: VecOp = op(0xef);
const PSHUFD: VecOp = op(0x70);
const UNPACK_64: VecOp = op(0x6c);
const ZERO: Option<(u64, u64)> = Some((0, 0));

#[derive(Clone, Copy)]
struct Lane {
    size: u64,
    /// The logarithm of the size.
    k: u8,
    float: bool,
    signed: bool,
}

impl F<'_, '_> {
    fn vec(&mut self, code: VecOp, a: V, b: V) -> V {
        self.emit(Op::Vec { code, a, b: Some(b) }, I::V128)
    }
    fn vec1(&mut self, code: VecOp, a: V) -> V {
        self.emit(Op::Vec { code, a, b: None }, I::V128)
    }
    /// 16 bytes that are known.
    fn pair(&mut self, lo: u64, hi: u64) -> V {
        if Some((lo, hi)) == ZERO {
            return self.emit(Op::Const(0), I::V128);
        }
        let a = self.word(lo);
        let a = self.vec1(VecOp::MOVD, a);
        if hi == 0 {
            return a;
        }
        let b = if lo == hi {
            a
        } else {
            let b = self.word(hi);
            self.vec1(VecOp::MOVD, b)
        };
        self.vec(UNPACK_64, a, b)
    }
    fn invert(&mut self, x: V) -> V {
        let ones = self.pair(u64::MAX, u64::MAX);
        self.vec(XOR, x, ones)
    }
    fn piece(&mut self, p: V, at: u64) -> V {
        let q = self.offset(p, at);
        self.load(q, I::V128)
    }
    fn set_piece(&mut self, p: V, at: u64, v: V) {
        let q = self.offset(p, at);
        self.store(q, v);
    }
    /// Computes 16 bytes after the other from the same place of the operands.
    fn registers_of<const N: usize>(&mut self, out: V, bytes: u64, from: [V; N], mut f: impl FnMut(&mut Self, [V; N]) -> V) -> Option<()> {
        if bytes == 0 || bytes % 16 != 0 {
            return None;
        }
        for at in (0..bytes).step_by(16) {
            let x = from.map(|p| self.piece(p, at));
            let r = f(self, x);
            self.set_piece(out, at, r);
        }
        Some(())
    }
    /// The bits of a number in the low lane, with zeros above.
    fn low(&mut self, v: V) -> V {
        let x = match self.f.ty(v) {
            I::F32 => self.emit(Op::Conv(Conv::Bitcast, v), I::I32),
            I::F64 => self.emit(Op::Conv(Conv::Bitcast, v), I::I64),
            I::I8 | I::I16 => self.resize(v, I::I32, false),
            _ => v,
        };
        self.vec1(VecOp::MOVD, x)
    }

    /// The same value in all lanes.
    pub fn splat(&mut self, v: V, bytes: u64, out: V) -> Option<()> {
        if bytes == 0 || bytes % 16 != 0 {
            return None;
        }
        let size = self.f.ty(v).size();
        let v = if size < 4 {
            // Fills 32 bits first.
            let wide = self.resize(v, I::I32, false);
            let k = self.int(I::I32, if size == 1 { 0x0101_0101 } else { 0x0001_0001 });
            self.bin(Bin::Mul, wide, k)
        } else {
            v
        };
        let low = self.low(v);
        let all = if size == 8 { self.vec(UNPACK_64, low, low) } else { self.vec1(PSHUFD.imm(0), low) };
        (0..bytes).step_by(16).for_each(|at| self.set_piece(out, at, all));
        Some(())
    }

    /// Computes an intrinsic with vector registers, if it can be done in a few instructions. `x`
    /// and `y` are the addresses of the first two operands.
    pub fn registers(&mut self, name: &str, vals: &[(Val, Ty)], t: Ty, x: V, y: Option<V>, out: V) -> Option<Val> {
        let lane_ty = self.lanes(vals[0].1).0;
        let l = self.shape(lane_ty)?;
        let bytes = self.layout(vals[0].1).size;
        let to = self.layout(t).size;
        match name {
            "bitmask" => return self.top_bits(l, bytes, t, x),
            "eq" | "ne" | "lt" | "le" | "gt" | "ge" if to == bytes => self.compare(name, l, bytes, x, y?, out),
            "shl" | "shr" => self.shift(name == "shl", l, lane_ty, bytes, x, y?, out),
            "neg" | "fabs" | "fsqrt" => self.unary(name, l, bytes, x, out),
            "select" => {
                let one = self.lanes(vals[1].1).0;
                let no = self.in_memory(vals[2].0, vals[2].1);
                if self.layout(one).size != l.size {
                    return None;
                }
                self.registers_of(out, bytes, [x, y?, no], |s, [m, a, b]| s.choose(m, a, b))
            }
            "shuffle" => {
                let index = self.index(vals[2])?;
                self.shuffle(l, bytes, x, y?, &index, out)
            }
            "cast" | "as" => {
                let one = self.lanes(t).0;
                let one = self.shape(one)?;
                self.widen(l, bytes, one, to, x, out)
            }
            "insert" => {
                let (Val::One(i), Val::One(v)) = (vals[1].0, vals[2].0) else { return None };
                let at = self.const_of(i)? * l.size;
                self.put_lane(l, bytes, x, at, v, out)
            }
            _ => self.two(name, l, bytes, x, y?, out),
        }?;
        Some(self.load_val(out, t))
    }
    fn shape(&mut self, t: Ty) -> Option<Lane> {
        let (size, float, signed) = (self.layout(t).size, self.is_float(t), self.is_signed(t));
        (matches!(size, 4 | 8) || !float && matches!(size, 1 | 2)).then(|| Lane { size, k: size.trailing_zeros() as u8, float, signed })
    }
    /// `a` where the bits of `m` are set, `b` elsewhere.
    fn choose(&mut self, m: V, a: V, b: V) -> V {
        let a = self.vec(AND, m, a);
        let b = self.vec(ANDN, m, b);
        self.vec(OR, a, b)
    }

    fn compare(&mut self, name: &str, l: Lane, bytes: u64, x: V, y: V, out: V) -> Option<()> {
        if l.float {
            let (swap, k) = match name {
                "eq" => (false, 0),
                "lt" => (false, 1),
                "le" => (false, 2),
                "ne" => (false, 4),
                "gt" => (true, 1),
                _ => (true, 2),
            };
            let code = VecOp::new(if l.size == 8 { P66 } else { 0 }, 1, 0xc2).imm(k);
            return self.registers_of(out, bytes, if swap { [y, x] } else { [x, y] }, |s, [a, b]| s.vec(code, a, b));
        }
        let equal = matches!(name, "eq" | "ne");
        if l.size == 8 {
            if !equal {
                return None;
            }
            return self.registers_of(out, bytes, [x, y], |s, [a, b]| {
                let halves = s.vec(op(0x76), a, b);
                let other = s.vec1(PSHUFD.imm(0xb1), halves);
                let both = s.vec(AND, halves, other);
                if name == "eq" { both } else { s.invert(both) }
            });
        }
        let (eq, gt) = (op(0x74 + l.k), op(0x64 + l.k));
        // The order without signs is that with signs after flipping the top bits.
        let flip = (!equal && !l.signed).then_some([0x8080_8080_8080_8080, 0x8000_8000_8000_8000, 0x8000_0000_8000_0000][l.k as usize]);
        self.registers_of(out, bytes, [x, y], |s, [mut a, mut b]| {
            if let Some(f) = flip {
                let f = s.pair(f, f);
                a = s.vec(XOR, a, f);
                b = s.vec(XOR, b, f);
            }
            let r = match name {
                "eq" | "ne" => s.vec(eq, a, b),
                "gt" | "le" => s.vec(gt, a, b),
                _ => s.vec(gt, b, a),
            };
            if matches!(name, "ne" | "le" | "ge") { s.invert(r) } else { r }
        })
    }

    fn unary(&mut self, name: &str, l: Lane, bytes: u64, x: V, out: V) -> Option<()> {
        let sign = if l.size == 8 { 1 << 63 } else { 0x8000_0000_8000_0000 };
        let prefix = if l.size == 8 { P66 } else { 0 };
        self.registers_of(out, bytes, [x], |s, [a]| match name {
            "fsqrt" => s.vec1(VecOp::new(prefix, 1, 0x51), a),
            "fabs" => {
                let rest = s.pair(!sign, !sign);
                s.vec(AND, a, rest)
            }
            _ if l.float => {
                let sign = s.pair(sign, sign);
                s.vec(XOR, a, sign)
            }
            _ => {
                let zero = s.pair(0, 0);
                s.vec(op(0xf8 + l.k), zero, a)
            }
        })
    }

    fn two(&mut self, name: &str, l: Lane, bytes: u64, x: V, y: V, out: V) -> Option<()> {
        let k = l.k;
        let code = match (name, l.float) {
            ("and", _) => AND,
            ("or", _) => OR,
            ("xor", _) => XOR,
            ("add" | "sub" | "mul" | "div", true) => {
                let o = match name {
                    "add" => 0x58,
                    "sub" => 0x5c,
                    "mul" => 0x59,
                    _ => 0x5e,
                };
                VecOp::new(if l.size == 8 { P66 } else { 0 }, 1, o)
            }
            ("add", _) => op([0xfc, 0xfd, 0xfe, 0xd4][k as usize]),
            ("sub", _) => op(0xf8 + k),
            ("mul", _) if k == 1 => op(0xd5),
            ("mul", _) if k > 1 => return self.registers_of(out, bytes, [x, y], |s, [a, b]| s.multiply(k, a, b)),
            ("saturating_add", _) if k < 2 => op(if l.signed { 0xec } else { 0xdc } + k),
            ("saturating_sub", _) if k < 2 => op(if l.signed { 0xe8 } else { 0xd8 } + k),
            _ => return None,
        };
        self.registers_of(out, bytes, [x, y], |s, [a, b]| s.vec(code, a, b))
    }
    /// Multiplies lanes of 4 or 8 bytes. There is only an instruction for the product of the low
    /// halves of lanes of 8.
    fn multiply(&mut self, k: u8, a: V, b: V) -> V {
        let half = op(0xf4);
        let low = self.vec(half, a, b);
        if k == 2 {
            let (c, d) = (self.vec1(PSHUFD.imm(0xf5), a), self.vec1(PSHUFD.imm(0xf5), b));
            let high = self.vec(half, c, d);
            let (low, high) = (self.vec1(PSHUFD.imm(0xe8), low), self.vec1(PSHUFD.imm(0xe8), high));
            return self.vec(op(0x62), low, high);
        }
        let (c, d) = (self.vec1(by(0x73, 2, 32), a), self.vec1(by(0x73, 2, 32), b));
        let (c, d) = (self.vec(half, c, b), self.vec(half, d, a));
        let mixed = self.vec(op(0xd4), c, d);
        let mixed = self.vec1(by(0x73, 6, 32), mixed);
        self.vec(op(0xd4), low, mixed)
    }

    /// Shifts each lane by the one of `y`. There are only instructions that shift all lanes by the
    /// same, which is what nearly all programs want; that they are the same is mostly seen later,
    /// when functions are put into each other, and the rest here falls away.
    #[allow(clippy::too_many_arguments)]
    fn shift(&mut self, left: bool, l: Lane, lane_ty: Ty, bytes: u64, x: V, y: V, out: V) -> Option<()> {
        let code = match (left, l.signed, l.k) {
            (_, _, 0) => return None,
            (true, _, k) => op(0xf0 + k),
            (false, false, k) => op(0xd0 + k),
            (false, true, 3) => return None,
            (false, true, k) => op(0xe0 + k),
        };
        if l.float || bytes == 0 || bytes % 16 != 0 {
            return None;
        }
        for at in (0..bytes).step_by(16) {
            let (a, b) = (self.piece(x, at), self.piece(y, at));
            let first = match l.k {
                1 => {
                    let low = self.vec1(VecOp::new(0xf2, 1, 0x70).imm(0), b);
                    self.vec1(PSHUFD.imm(0), low)
                }
                2 => self.vec1(PSHUFD.imm(0), b),
                _ => self.vec1(PSHUFD.imm(0x44), b),
            };
            let same = self.vec(op(0x74), first, b);
            let same = self.emit(Op::Vec { code: VecOp::MOVMSK, a: same, b: None }, I::I32);
            let all = self.int(I::I32, 0xffff);
            let same = self.cmp(Cmp::Eq, same, all);
            let (one, each, end) = (self.new_block(), self.new_block(), self.new_block());
            self.cond_br(same, one, each);
            self.at = one;
            // The instruction takes the low 8 bytes as the number.
            let n = if l.k == 3 { b } else { self.vec1(by(0x73, 2, 64 - 8 * l.size), b) };
            let r = self.vec(code, a, n);
            self.set_piece(out, at, r);
            self.br(end);
            self.at = each;
            for k in at / l.size..(at + 16) / l.size {
                let (a, b) = (self.lane(x, lane_ty, k), self.lane(y, lane_ty, k));
                let v = self.binary(if left { K::Shl } else { K::Shr }, a, b, lane_ty, lane_ty);
                self.set_lane(out, lane_ty, k, v);
            }
            self.br(end);
            self.at = end;
        }
        Some(())
    }

    /// The top bit of each lane, as an integer.
    fn top_bits(&mut self, l: Lane, bytes: u64, t: Ty, x: V) -> Option<Val> {
        let Abi::One(i) = self.layout(t).abi else { return None };
        if bytes == 0 || bytes % 16 != 0 || bytes / l.size > 64 {
            return None;
        }
        let mut all = None;
        for at in (0..bytes).step_by(16) {
            let mut a = self.piece(x, at);
            let code = match l.k {
                0 => VecOp::MOVMSK,
                1 => {
                    let zero = self.pair(0, 0);
                    a = self.vec(op(0x63), a, zero);
                    VecOp::MOVMSK
                }
                2 => VecOp::new(0, 1, 0x50),
                _ => VecOp::new(P66, 1, 0x50),
            };
            let bits = self.emit(Op::Vec { code, a, b: None }, I::I32);
            let bits = self.resize(bits, I::I64, false);
            all = Some(match all {
                None => bits,
                Some(all) => {
                    let n = self.word(at / l.size);
                    let bits = self.bin(Bin::Shl, bits, n);
                    self.bin(Bin::Or, all, bits)
                }
            });
        }
        Some(Val::One(self.resize(all?, i, false)))
    }

    /// The numbers of the lanes for a shuffle, which are always constant: data, or the code of a
    /// `const` block just before.
    fn index(&mut self, (v, t): (Val, Ty)) -> Option<Vec<u64>> {
        let (p, n) = (self.in_memory(v, t), self.layout(t).size);
        (0..n / 4).map(|k| self.known_word(p, 4 * k)).collect()
    }
    /// The 4 bytes at an address, if this block shows that they are constant.
    fn known_word(&mut self, p: V, at: u64) -> Option<u64> {
        let (mut p, start) = self.known.base_of(p);
        let mut at = start + at;
        let mut k = self.f.blocks[self.at.idx()].len();
        loop {
            if let Op::SymAddr(s) = self.f.inst(p).op {
                self.l.make(s);
                let Def::Data(d) = &self.l.m.syms[s.idx()].def else { return None };
                let b = d.bytes.get(at as usize..at as usize + 4)?;
                return Some(u32::from_le_bytes(b.try_into().unwrap()) as u64);
            }
            k = k.checked_sub(1)?;
            // Who writes, how much, and what.
            let (to, n, what) = match self.f.inst(self.f.blocks[self.at.idx()][k]).op {
                Op::Store { ptr, val } => (ptr, self.f.ty(val).size() as u64, Ok(val)),
                Op::MemCopy { dst, src, len } => (dst, self.const_of(len)?, Err(src)),
                Op::Const(_) | Op::SymAddr(_) | Op::Bin(..) | Op::Un(..) | Op::Cmp(..) | Op::Conv(..) | Op::Select { .. } | Op::Vec { .. } | Op::Load(_) => {
                    continue;
                }
                _ => return None,
            };
            let (to, from) = self.known.base_of(to);
            if !matches!(self.f.inst(to).op, Op::Alloca { .. }) {
                return None;
            }
            if to != p || at + 4 <= from || from + n <= at {
                continue;
            }
            match what {
                Ok(v) if (from, n) == (at, 4) => return self.calculate(v, 16),
                Err(src) if from <= at && at + 4 <= from + n => {
                    let (base, start) = self.known.base_of(src);
                    (p, at) = (base, start + at - from);
                }
                _ => return None,
            }
        }
    }
    /// A value that is calculated from constants only.
    fn calculate(&self, v: V, depth: u32) -> Option<u64> {
        let ty = self.f.ty(v);
        let of = |v: V| if depth > 0 { self.calculate(v, depth - 1) } else { None };
        match self.f.inst(v).op {
            Op::Const(k) => Some(k),
            Op::Bin(op, a, b) => crate::interp::binary(op, of(a)?, of(b)?, ty).ok(),
            Op::Conv(op, a) => Some(crate::interp::convert(op, of(a)?, self.f.ty(a), ty)),
            _ => None,
        }
        .map(|x| crate::known::mask(ty, x))
    }
    /// Picks lanes of `x` followed by `y`.
    fn shuffle(&mut self, l: Lane, bytes: u64, x: V, y: V, index: &[u64], out: V) -> Option<()> {
        let size = l.size;
        let (n, to) = (bytes / size, size * index.len() as u64);
        let place = |i: u64| if i < n { (x, i * size) } else { (y, (i - n) * size) };
        // Lanes that follow each other are copied: half vectors, or two after each other.
        let runs = index.chunks((16 / size) as usize);
        let whole = |r: &[u64]| r.windows(2).all(|w| w[1] == w[0] + 1) && (r[0] < n) == (r[r.len() - 1] < n);
        if runs.clone().all(whole) {
            let parts: Vec<_> = runs
                .map(|r| {
                    let (p, at) = place(r[0]);
                    let ty = match r.len() as u64 * size {
                        16 => I::V128,
                        8 => I::I64,
                        4 => I::I32,
                        _ => return None,
                    };
                    let q = self.offset(p, at);
                    Some(self.load(q, ty))
                })
                .collect::<Option<_>>()?;
            for (k, v) in parts.into_iter().enumerate() {
                self.set_piece(out, 16 * k as u64, v);
            }
            return Some(());
        }
        if bytes != 16 || to != 16 {
            return None;
        }
        // For each lane: whether it is from `y`, and which one it is there.
        let from: Vec<(bool, u64)> = index.iter().map(|&i| (i >= n, i % n)).collect();
        let is = |f: &dyn Fn(u64) -> (bool, u64)| (0..n).all(|k| from[k as usize] == f(k));
        let (a, b) = (self.piece(x, 0), self.piece(y, 0));
        let of = |second: bool| if second { b } else { a };
        let mut r = None;
        for (p, q) in [(false, true), (true, false), (false, false), (true, true)] {
            for (o, start) in [([0x60, 0x61, 0x62, 0x6c][l.k as usize], 0), ([0x68, 0x69, 0x6a, 0x6d][l.k as usize], n / 2)] {
                if r.is_none() && is(&|k| (if k % 2 == 0 { p } else { q }, start + k / 2)) {
                    r = Some(self.vec(op(o), of(p), of(q)));
                }
            }
        }
        if r.is_none() && size >= 4 {
            // The parts of 4 bytes.
            let words: Vec<(bool, u64)> = from.iter().flat_map(|p| (0..size / 4).map(move |w| (p.0, p.1 * (size / 4) + w))).collect();
            let k = words.iter().rev().fold(0, |k, w| k << 2 | w.1 as u8);
            let (p, q) = (words[0].0, words[2].0);
            if words[1].0 == p && words[3].0 == q {
                r = Some(if p == q { self.vec1(PSHUFD.imm(k), of(p)) } else { self.vec(VecOp::new(0, 1, 0xc6).imm(k), of(p), of(q)) });
            }
        }
        // Lanes of 2 bytes that stay in their half.
        if r.is_none() && size == 2 && from.iter().all(|p| p.0 == from[0].0) && (0..8).all(|k| from[k].1 as usize / 4 == k / 4) {
            let mut v = of(from[0].0);
            for (half, prefix) in [(0, 0xf2), (4, 0xf3)] {
                let k = (0..4).rev().fold(0, |k, i| k << 2 | (from[half + i].1 % 4) as u8);
                if k != 0xe4 {
                    v = self.vec1(VecOp::new(prefix, 1, 0x70).imm(k), v);
                }
            }
            r = Some(v);
        }
        // The end of one, then the start of the other.
        for (p, q) in [(false, true), (true, false), (false, false), (true, true)] {
            for n_out in 1..n {
                if r.is_none() && is(&|k| if k + n_out < n { (p, k + n_out) } else { (q, k + n_out - n) }) {
                    let low = self.vec1(by(0x73, 3, n_out * size), of(p));
                    let high = self.vec1(by(0x73, 7, 16 - n_out * size), of(q));
                    r = Some(self.vec(OR, low, high));
                }
            }
        }
        // Each lane stays in its place.
        if r.is_none() && is(&|k| (from[k as usize].0, k)) {
            let mut m = [0u8; 16];
            (0..n).filter(|&k| !from[k as usize].0).for_each(|k| m[(k * size) as usize..][..size as usize].fill(0xff));
            let half = |k: usize| u64::from_le_bytes(m[k..k + 8].try_into().unwrap());
            let m = self.pair(half(0), half(8));
            r = Some(self.choose(m, a, b));
        }
        self.set_piece(out, 0, r?);
        Some(())
    }

    /// Makes integers wider, or floats of integers.
    fn widen(&mut self, l: Lane, bytes: u64, one: Lane, to: u64, x: V, out: V) -> Option<()> {
        if one.float {
            let same = l.size == 4 && l.signed && !l.float && one.size == 4;
            return if same { self.registers_of(out, bytes, [x], |s, [a]| s.vec1(VecOp::new(0, 1, 0x5b), a)) } else { None };
        }
        if l.float || one.size <= l.size || to != 16 {
            return None;
        }
        let ty = match bytes {
            2 => I::I16,
            4 => I::I32,
            8 => I::I64,
            _ => return None,
        };
        let v = self.load(x, ty);
        let mut v = self.low(v);
        for k in l.k..one.k {
            let zero = self.pair(0, 0);
            // What each lane gets above it.
            let high = if l.signed { self.vec(op(0x64 + k), zero, v) } else { zero };
            v = self.vec(op(0x60 + k), v, high);
        }
        self.set_piece(out, 0, v);
        Some(())
    }

    /// `x` with another value at `at`.
    fn put_lane(&mut self, l: Lane, bytes: u64, x: V, at: u64, v: V, out: V) -> Option<()> {
        if bytes == 0 || bytes % 16 != 0 || at >= bytes || self.f.ty(v).size() as u64 != l.size {
            return None;
        }
        let (start, at) = (at / 16 * 16, at % 16);
        let old = self.piece(x, start);
        if bytes > 16 {
            self.copy(out, x, bytes);
        }
        let mut new = self.low(v);
        if at != 0 {
            new = self.vec1(by(0x73, 7, at), new);
        }
        let ones = (u64::MAX >> (64 - 8 * l.size)) << (8 * (at % 8));
        let place = if at < 8 { self.pair(ones, 0) } else { self.pair(0, ones) };
        let rest = self.vec(ANDN, place, old);
        let r = self.vec(OR, rest, new);
        self.set_piece(out, start, r);
        Some(())
    }
}
