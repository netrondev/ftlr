//! Vector intrinsics that are one or a few machine instructions. What this module turns down,
//! `intrinsics` does lane by lane. Longer vectors are done in pieces of 16 bytes, or of 32 in
//! functions compiled for AVX2.

use ftl_ir::{Op, Ty as T, Value as V, VecOp};

use crate::builder::Builder;

const P66: u8 = 0x66;
const fn op(o: u8) -> VecOp {
    VecOp::new(P66, 1, o)
}
const AND: VecOp = op(0xdb);
const ANDN: VecOp = op(0xdf);
const OR: VecOp = op(0xeb);
const XOR: VecOp = op(0xef);
const PSHUFD: VecOp = op(0x70);
const PUNPCKLQDQ: VecOp = op(0x6c);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Lane {
    /// Width in bytes and whether signed.
    Int(u64, bool),
    F32,
    F64,
}
impl Lane {
    pub fn size(self) -> u64 {
        match self {
            Lane::Int(n, _) => n,
            Lane::F32 => 4,
            Lane::F64 => 8,
        }
    }
}

impl Builder<'_, '_> {
    /// The type of one piece of a vector of `bytes` bytes.
    pub fn piece(&self, bytes: u64) -> Option<T> {
        match bytes {
            0 => None,
            n if n % 32 == 0 && self.has_feature("avx2") => Some(T::V256),
            n if n % 16 == 0 => Some(T::V128),
            _ => None,
        }
    }
    fn vec(&mut self, t: T, code: VecOp, a: V, b: V) -> V {
        self.emit(Op::Vec { code, a, b: Some(b) }, t)
    }
    fn vec1(&mut self, t: T, code: VecOp, a: V) -> V {
        self.emit(Op::Vec { code, a, b: None }, t)
    }
    /// Computes `bytes` bytes piece by piece from vectors in memory; gives the address.
    pub fn pieces<const N: usize>(&mut self, bytes: u64, from: [V; N], mut f: impl FnMut(&mut Self, T, [V; N]) -> V) -> Option<V> {
        let t = self.piece(bytes)?;
        let out = self.temp(bytes, 16);
        for at in (0..bytes as i64).step_by(t.size() as usize) {
            let x = from.map(|p| {
                let q = self.offset(p, at);
                self.emit(Op::Load(q), t)
            });
            let r = f(self, t, x);
            let q = self.offset(out, at);
            self.effect(Op::Store { ptr: q, val: r });
        }
        Some(out)
    }
    /// The same 8 bytes in every quadword.
    fn repeat(&mut self, t: T, bits: u64) -> V {
        if bits == 0 {
            return self.emit(Op::Const(0), t);
        }
        let k = self.emit(Op::Const(bits), T::I64);
        let x = self.vec1(T::V128, VecOp::MOVD, k);
        match t {
            T::V256 => self.vec1(t, VecOp::new(P66, 2, 0x59), x), // vpbroadcastq
            _ => self.vec(t, PUNPCKLQDQ, x, x),
        }
    }
    fn invert(&mut self, t: T, x: V) -> V {
        let ones = self.repeat(t, u64::MAX);
        self.vec(t, XOR, x, ones)
    }

    pub fn vector_splat(&mut self, bytes: u64, lane: u64, x: V) -> Option<V> {
        let t = self.piece(bytes)?;
        let ty = self.ty_of(x);
        let mut x = match ty {
            T::F32 => self.emit(Op::Conv(ftl_ir::Conv::Bitcast, x), T::I32),
            T::F64 => self.emit(Op::Conv(ftl_ir::Conv::Bitcast, x), T::I64),
            _ => x,
        };
        if lane < 4 {
            // Fill 32 bits first.
            let wide = self.emit(Op::Conv(ftl_ir::Conv::ZExt, x), T::I32);
            let k = self.emit(Op::Const(if lane == 1 { 0x0101_0101 } else { 0x0001_0001 }), T::I32);
            x = self.emit(Op::Bin(ftl_ir::Bin::Mul, wide, k), T::I32);
        }
        let low = self.vec1(T::V128, VecOp::MOVD, x);
        let all = match (t, lane) {
            (T::V256, 8) => self.vec1(t, VecOp::new(P66, 2, 0x59), low),
            (T::V256, _) => self.vec1(t, VecOp::new(P66, 2, 0x58), low),
            (_, 8) => self.vec(t, PUNPCKLQDQ, low, low),
            _ => self.vec1(t, PSHUFD.imm(0), low),
        };
        let out = self.temp(bytes, 16);
        for at in (0..bytes as i64).step_by(t.size() as usize) {
            let q = self.offset(out, at);
            self.effect(Op::Store { ptr: q, val: all });
        }
        Some(out)
    }

    pub fn vector_compare(&mut self, name: &str, lane: Lane, bytes: u64, x: V, y: V) -> Option<V> {
        if let Lane::F32 | Lane::F64 = lane {
            let (swap, k) = match name {
                "eq" => (false, 0),
                "lt" => (false, 1),
                "le" => (false, 2),
                "ne" => (false, 4),
                "gt" => (true, 1),
                _ => (true, 2),
            };
            let code = VecOp::new(if lane == Lane::F64 { P66 } else { 0 }, 1, 0xc2).imm(k);
            return self.pieces(bytes, if swap { [y, x] } else { [x, y] }, |s, t, [a, b]| s.vec(t, code, a, b));
        }
        let Lane::Int(size @ (1 | 2 | 4), signed) = lane else { return None };
        let k = size.trailing_zeros() as u8;
        let (eq, gt) = (op(0x74 + k), op(0x64 + k));
        let order = name != "eq" && name != "ne";
        // Unsigned order is signed order after flipping the top bits.
        let flip = (order && !signed).then_some([0x8080_8080_8080_8080, 0x8000_8000_8000_8000, 0x8000_0000_8000_0000][k as usize]);
        self.pieces(bytes, [x, y], |s, t, [mut a, mut b]| {
            if let Some(f) = flip {
                let f = s.repeat(t, f);
                a = s.vec(t, XOR, a, f);
                b = s.vec(t, XOR, b, f);
            }
            match name {
                "eq" => s.vec(t, eq, a, b),
                "gt" => s.vec(t, gt, a, b),
                "lt" => s.vec(t, gt, b, a),
                "ne" => {
                    let e = s.vec(t, eq, a, b);
                    s.invert(t, e)
                }
                "le" => {
                    let g = s.vec(t, gt, a, b);
                    s.invert(t, g)
                }
                _ => {
                    let l = s.vec(t, gt, b, a);
                    s.invert(t, l)
                }
            }
        })
    }

    pub fn vector_binary(&mut self, name: &str, lane: Lane, bytes: u64, x: V, y: V) -> Option<V> {
        let code = match (name, lane) {
            ("and", _) => AND,
            ("or", _) => OR,
            ("xor", _) => XOR,
            ("add" | "sub" | "mul" | "div", Lane::F32 | Lane::F64) => {
                let o = match name {
                    "add" => 0x58,
                    "sub" => 0x5c,
                    "mul" => 0x59,
                    _ => 0x5e,
                };
                VecOp::new(if lane == Lane::F64 { P66 } else { 0 }, 1, o)
            }
            ("add", Lane::Int(n @ (1 | 2 | 4 | 8), _)) => op([0xfc, 0xfd, 0xfe, 0xd4][n.trailing_zeros() as usize]),
            ("sub", Lane::Int(n @ (1 | 2 | 4 | 8), _)) => op([0xf8, 0xf9, 0xfa, 0xfb][n.trailing_zeros() as usize]),
            ("mul", Lane::Int(2, _)) => op(0xd5),
            ("mul", Lane::Int(4, _)) if self.has_feature("sse4.1") => VecOp::new(P66, 2, 0x40),
            ("saturating_add", Lane::Int(1, false)) => op(0xdc),
            ("saturating_add", Lane::Int(2, false)) => op(0xdd),
            ("saturating_add", Lane::Int(1, true)) => op(0xec),
            ("saturating_add", Lane::Int(2, true)) => op(0xed),
            ("saturating_sub", Lane::Int(1, false)) => op(0xd8),
            ("saturating_sub", Lane::Int(2, false)) => op(0xd9),
            ("saturating_sub", Lane::Int(1, true)) => op(0xe8),
            ("saturating_sub", Lane::Int(2, true)) => op(0xe9),
            _ => return None,
        };
        self.pieces(bytes, [x, y], |s, t, [a, b]| s.vec(t, code, a, b))
    }

    /// Shifts every lane by the same constant, which is less than the lane's width.
    pub fn vector_shift(&mut self, left: bool, lane: Lane, bytes: u64, x: V, by: u8) -> Option<V> {
        let (o, ext) = match (left, lane) {
            (_, Lane::Int(8, true)) if !left => return None,
            (true, Lane::Int(2 | 4 | 8, _)) => (0, 6),
            (false, Lane::Int(2 | 4 | 8, false)) => (0, 2),
            (false, Lane::Int(2 | 4, true)) => (0, 4),
            _ => return None,
        };
        let o: u8 = o + 0x70 + lane.size().trailing_zeros() as u8;
        let code = VecOp { imm: Some(by), ext: Some(ext), ..op(o) };
        self.pieces(bytes, [x], |s, t, [a]| s.vec1(t, code, a))
    }

    /// `m` has lanes of all ones or all zeros.
    pub fn vector_select(&mut self, bytes: u64, m: V, x: V, y: V) -> Option<V> {
        self.pieces(bytes, [m, x, y], |s, t, [m, a, b]| {
            let a = s.vec(t, AND, m, a);
            let b = s.vec(t, ANDN, m, b);
            s.vec(t, OR, a, b)
        })
    }

    /// The top bit of each lane, as an integer.
    pub fn vector_bitmask(&mut self, lane: u64, bytes: u64, x: V) -> Option<V> {
        let code = match lane {
            1 => VecOp::MOVMSK,
            4 => VecOp::new(0, 1, 0x50),
            8 => VecOp::new(P66, 1, 0x50),
            _ => return None,
        };
        let t = self.piece(bytes)?;
        let (per, lanes) = (t.size() as u64 / lane, bytes / lane);
        if lanes > 64 {
            return None;
        }
        let mut acc = None;
        for k in 0..bytes / t.size() as u64 {
            let q = self.offset(x, (k * t.size() as u64) as i64);
            let v = self.emit(Op::Load(q), t);
            let bits = self.emit(Op::Vec { code, a: v, b: None }, T::I32);
            let mut bits = self.emit(Op::Conv(ftl_ir::Conv::ZExt, bits), T::I64);
            if let Some(acc) = acc {
                let n = self.emit(Op::Const(k * per), T::I64);
                bits = self.emit(Op::Bin(ftl_ir::Bin::Shl, bits, n), T::I64);
                bits = self.emit(Op::Bin(ftl_ir::Bin::Or, acc, bits), T::I64);
            }
            acc = Some(bits);
        }
        acc
    }

    /// `index` picks from the lanes of `x` followed by those of `y`, all `lane` bytes wide; `n` is
    /// the number of lanes of each.
    pub fn vector_shuffle(&mut self, lane: u64, n: u64, x: V, y: V, index: &[u64]) -> Option<V> {
        let bytes = lane * index.len() as u64;
        // Runs of adjacent lanes are plain copies: half vectors, concatenations.
        let runs = index.chunks((16 / lane).max(1) as usize);
        let whole = |r: &[u64]| r.windows(2).all(|w| w[1] == w[0] + 1) && (r[0] < n) == (r[r.len() - 1] < n);
        if self.piece(bytes) != Some(T::V256) && runs.clone().all(whole) && lane * n >= 16 {
            let out = self.temp(bytes, 16);
            for (k, r) in runs.enumerate() {
                let (p, i) = if r[0] < n { (x, r[0]) } else { (y, r[0] - n) };
                let from = self.offset(p, (i * lane) as i64);
                let to = self.offset(out, 16 * k as i64);
                if r.len() as u64 * lane == 16 {
                    let v = self.emit(Op::Load(from), T::V128);
                    self.effect(Op::Store { ptr: to, val: v });
                } else {
                    self.copy(to, from, r.len() as u64 * lane);
                }
            }
            return Some(out);
        }
        if bytes != lane * n || !matches!(bytes, 16 | 32) || self.piece(bytes)?.size() as u64 != bytes {
            return None;
        }
        // The rest works within each 16 bytes, the same way in both.
        let per = 16 / lane;
        let halves = bytes / 16;
        // For each lane of a half: which operand, and which lane of that operand's half.
        let mut pattern = vec![];
        for k in 0..per {
            let mut one = None;
            for h in 0..halves {
                let i = index[(h * per + k) as usize];
                let (second, i) = (i >= n, i % n);
                let here = (i / per == h).then_some((second, i % per))?;
                if *one.get_or_insert(here) != here {
                    return None;
                }
            }
            pattern.push(one.unwrap());
        }
        let is = |f: &dyn Fn(u64) -> (bool, u64)| (0..per).all(|k| pattern[k as usize] == f(k));
        let size = lane.trailing_zeros() as usize;
        if size > 3 {
            return None;
        }
        for (a, b, swap) in [(false, true, false), (true, false, true), (false, false, false), (true, true, true)] {
            let (p, q) = if swap { (y, x) } else { (x, y) };
            let q = if a == b { p } else { q };
            for (o, from) in [([0x60, 0x61, 0x62, 0x6c][size], 0), ([0x68, 0x69, 0x6a, 0x6d][size], per / 2)] {
                if is(&|k| (if k % 2 == 0 { a } else { b }, from + k / 2)) {
                    return self.pieces(bytes, [p, q], |s, t, [a, b]| s.vec(t, op(o), a, b));
                }
            }
            // The end of one operand followed by the start of the other.
            for by in (1..per).filter(|_| self.has_feature("ssse3")) {
                if is(&|k| if k + by < per { (a, k + by) } else { (b, k + by - per) }) {
                    let code = VecOp::new(P66, 3, 0x0f).imm((by * lane) as u8);
                    return self.pieces(bytes, [q, p], |s, t, [a, b]| s.vec(t, code, a, b));
                }
            }
        }
        if lane >= 4 && pattern.iter().all(|p| p.0 == pattern[0].0) {
            let words: Vec<u64> = pattern.iter().flat_map(|p| (0..lane / 4).map(move |w| p.1 * (lane / 4) + w)).collect();
            let k = words.iter().rev().fold(0, |k, w| k << 2 | *w as u8);
            let from = if pattern[0].0 { y } else { x };
            return self.pieces(bytes, [from], |s, t, [a]| s.vec1(t, PSHUFD.imm(k), a));
        }
        None
    }

    /// LLVM's names for single instructions with two vector operands.
    pub fn vector_named(&mut self, name: &str, bytes: u64, x: V, y: V) -> Option<V> {
        let code = match name.strip_prefix("llvm.x86.")? {
            "ssse3.pshuf.b.128" | "avx2.pshuf.b" => VecOp::new(P66, 2, 0),
            "sse2.pmulhu.w" | "avx2.pmulhu.w" => op(0xe4),
            "sse2.pmulh.w" | "avx2.pmulh.w" => op(0xe5),
            "sse2.pmadd.wd" | "avx2.pmadd.wd" => op(0xf5),
            "sse2.psad.bw" | "avx2.psad.bw" => op(0xf6),
            "sse2.packsswb.128" | "avx2.packsswb" => op(0x63),
            "sse2.packssdw.128" | "avx2.packssdw" => op(0x6b),
            "sse2.packuswb.128" | "avx2.packuswb" => op(0x67),
            "sse2.pavg.b" | "avx2.pavg.b" => op(0xe0),
            "sse2.pavg.w" | "avx2.pavg.w" => op(0xe3),
            "sse41.packusdw" | "avx2.packusdw" => VecOp::new(P66, 2, 0x2b),
            "ssse3.pmul.hr.sw.128" | "avx2.pmul.hr.sw" => VecOp::new(P66, 2, 0x0b),
            "ssse3.psign.b.128" | "avx2.psign.b" => VecOp::new(P66, 2, 8),
            "ssse3.psign.w.128" | "avx2.psign.w" => VecOp::new(P66, 2, 9),
            "ssse3.psign.d.128" | "avx2.psign.d" => VecOp::new(P66, 2, 0x0a),
            "ssse3.pmadd.ub.sw.128" | "avx2.pmadd.ub.sw" => VecOp::new(P66, 2, 4),
            _ => return None,
        };
        self.pieces(bytes, [x, y], |s, t, [a, b]| s.vec(t, code, a, b))
    }
}
