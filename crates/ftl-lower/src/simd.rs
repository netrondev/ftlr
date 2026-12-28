//! Vector intrinsics. The common ones work on whole registers (see `vector`); everything else goes
//! lane by lane through memory.

use ftl_ir::{Bin, Cmp, Op, Ty as I, Value as V};
use ftl_syntax::Kind as K;
use ftl_types::ty::*;

use crate::Abi;
use crate::body::{F, Val};

impl F<'_, '_> {
    /// The type of the lanes and their number.
    pub fn lanes(&mut self, t: Ty) -> (Ty, u64) {
        if let Some(&a) = self.field_types(t).first()
            && let Kind::Array(x, n) = self.kind(a)
            && let Kind::Const(n) = self.kind(n)
        {
            return (x, n);
        }
        let n = self.field_types(t);
        (n.first().copied().unwrap_or(U8), n.len() as u64)
    }
    pub fn lane(&mut self, p: V, t: Ty, k: u64) -> Val {
        let size = self.layout(t).size;
        let q = self.offset(p, k * size);
        self.load_val(q, t)
    }
    pub fn set_lane(&mut self, p: V, t: Ty, k: u64, v: Val) {
        let size = self.layout(t).size;
        let q = self.offset(p, k * size);
        self.store_val(q, v, t);
    }
    pub fn simd(&mut self, name: &str, l: List, vals: &[(Val, Ty)], t: Ty, to: Option<V>) -> Val {
        let types = self.l.c.t.get(l).to_vec();
        let vt = vals[0].1;
        if name == "splat"
            && let Val::One(v) = vals[0].0
        {
            let out = to.unwrap_or_else(|| self.temp(t));
            let bytes = self.layout(t).size;
            if self.splat(v, bytes, out).is_some() {
                return self.load_val(out, t);
            }
        }
        let x = self.in_memory(vals[0].0, vt);
        let y = if vals.len() > 1 { Some(self.in_memory(vals[1].0, vals[1].1)) } else { None };
        let (lane, n) = self.lanes(vt);
        let size = self.layout(lane).size;
        let bytes = size * n;
        let out = match to {
            Some(p) => p,
            None => self.temp(t),
        };
        let done = |s: &mut Self| s.load_val(out, t);
        if let Some(v) = self.registers(name, vals, t, x, y, out) {
            return v;
        }
        match name {
            "eq" | "ne" | "lt" | "le" | "gt" | "ge" => {
                let kind = match name {
                    "eq" => K::Eq,
                    "ne" => K::Ne,
                    "lt" => K::Lt,
                    "le" => K::Le,
                    "gt" => K::Gt,
                    _ => K::Ge,
                };
                let (mask, _) = self.lanes(t);
                let Abi::One(i) = self.layout(mask).abi else { return done(self) };
                for k in 0..n {
                    let (a, b) = (self.lane(x, lane, k), self.lane(y.unwrap(), lane, k));
                    if let Val::One(c) = self.binary(kind, a, b, lane, lane) {
                        let (ones, zero) = (self.int(i, u64::MAX >> (64 - i.bits())), self.int(i, 0));
                        let m = self.select(c, ones, zero);
                        self.set_lane(out, mask, k, Val::One(m));
                    }
                }
                done(self)
            }
            "and" | "or" | "xor" | "add" | "sub" | "mul" | "div" | "rem" | "shl" | "shr" | "saturating_add" | "saturating_sub" => {
                for k in 0..n {
                    let (a, b) = (self.lane(x, lane, k), self.lane(y.unwrap(), lane, k));
                    let v = match name {
                        "saturating_add" | "saturating_sub" => {
                            let f = self.l.c.t.list(&[lane]);
                            self.numeric(name, f, vec![(a, lane), (b, lane)], lane)
                        }
                        _ => {
                            let kind = match name {
                                "and" => K::BitAnd,
                                "or" => K::BitOr,
                                "xor" => K::BitXor,
                                "add" => K::Add,
                                "sub" => K::Sub,
                                "mul" => K::Mul,
                                "div" => K::Div,
                                "rem" => K::Rem,
                                "shl" => K::Shl,
                                _ => K::Shr,
                            };
                            self.binary(kind, a, b, lane, lane)
                        }
                    };
                    self.set_lane(out, lane, k, v);
                }
                done(self)
            }
            "splat" => {
                let (lane, n) = self.lanes(t);
                for k in 0..n {
                    self.set_lane(out, lane, k, vals[0].0);
                }
                done(self)
            }
            "neg" => {
                for k in 0..n {
                    let a = self.lane(x, lane, k);
                    let v = self.neg(a, lane);
                    self.set_lane(out, lane, k, v);
                }
                done(self)
            }
            "bitmask" => {
                let Abi::One(i) = self.layout(t).abi else {
                    self.problem("a mask for many lanes");
                    return done(self);
                };
                let mut acc = self.int(i, 0);
                for k in 0..n {
                    if let Val::One(a) = self.lane(x, lane, k) {
                        let j = self.f.ty(a);
                        let top = self.int(j, j.bits() as u64 - 1);
                        let bit = self.bin(Bin::Shr, a, top);
                        let bit = self.resize(bit, i, false);
                        let by = self.int(i, k);
                        let bit = self.bin(Bin::Shl, bit, by);
                        acc = self.bin(Bin::Or, acc, bit);
                    }
                }
                Val::One(acc)
            }
            "extract" | "extract_dyn" => {
                let i = self.index_of(vals[1].0);
                let q = self.element(x, i, lane);
                self.load_val(q, lane)
            }
            "insert" | "insert_dyn" => {
                self.copy(out, x, bytes);
                let i = self.index_of(vals[1].0);
                let q = self.element(out, i, lane);
                self.store_val(q, vals[2].0, lane);
                done(self)
            }
            "shuffle" => {
                // Both one after the other, and then lanes of them.
                let both = self.alloca(bytes * 2, 16);
                self.copy(both, x, bytes);
                let q = self.offset(both, bytes);
                self.copy(q, y.unwrap(), bytes);
                let index = self.in_memory(vals[2].0, vals[2].1);
                let (_, m) = self.lanes(vals[2].1);
                for k in 0..m {
                    let q = self.offset(index, k * 4);
                    let i = self.load(q, I::I32);
                    let i = self.resize(i, I::I64, false);
                    let q = self.element(both, i, lane);
                    let v = self.load_val(q, lane);
                    self.set_lane(out, lane, k, v);
                }
                done(self)
            }
            "select" => {
                let (one, n) = self.lanes(vals[1].1);
                let no = self.in_memory(vals[2].0, vals[2].1);
                for k in 0..n {
                    let Val::One(m) = self.lane(x, lane, k) else { break };
                    let i = self.f.ty(m);
                    let zero = self.int(i, 0);
                    let c = self.cmp(Cmp::Ne, m, zero);
                    if let (Val::One(a), Val::One(b)) = (self.lane(y.unwrap(), one, k), self.lane(no, one, k)) {
                        let v = self.select(c, a, b);
                        self.set_lane(out, one, k, Val::One(v));
                    }
                }
                done(self)
            }
            "cast" | "as" | "cast_ptr" => {
                let (to, _) = self.lanes(t);
                for k in 0..n {
                    let a = self.lane(x, lane, k);
                    let v = self.cast(a, lane, to);
                    self.set_lane(out, to, k, v);
                }
                done(self)
            }
            "reduce_add_ordered"
            | "reduce_mul_ordered"
            | "reduce_add_unordered"
            | "reduce_mul_unordered"
            | "reduce_and"
            | "reduce_or"
            | "reduce_xor"
            | "reduce_min"
            | "reduce_max" => {
                let ordered = name.ends_with("_ordered");
                let mut acc = if ordered { vals[1].0 } else { self.lane(x, lane, 0) };
                for k in (!ordered as u64)..n {
                    let a = self.lane(x, lane, k);
                    acc = match name {
                        "reduce_add_ordered" | "reduce_add_unordered" => self.binary(K::Add, acc, a, lane, lane),
                        "reduce_mul_ordered" | "reduce_mul_unordered" => self.binary(K::Mul, acc, a, lane, lane),
                        "reduce_and" => self.binary(K::BitAnd, acc, a, lane, lane),
                        "reduce_or" => self.binary(K::BitOr, acc, a, lane, lane),
                        "reduce_xor" => self.binary(K::BitXor, acc, a, lane, lane),
                        _ => {
                            let less = self.binary(if name == "reduce_min" { K::Lt } else { K::Gt }, a, acc, lane, lane);
                            match (less, a, acc) {
                                (Val::One(c), Val::One(a), Val::One(b)) => Val::One(self.select(c, a, b)),
                                _ => acc,
                            }
                        }
                    };
                }
                acc
            }
            "reduce_all" | "reduce_any" => {
                let mut acc = None;
                for k in 0..n {
                    if let Val::One(a) = self.lane(x, lane, k) {
                        acc = Some(match acc {
                            Some(b) => self.bin(if name == "reduce_all" { Bin::And } else { Bin::Or }, a, b),
                            None => a,
                        });
                    }
                }
                let a = acc.unwrap();
                let zero = self.int(self.f.ty(a), 0);
                Val::One(self.cmp(Cmp::Ne, a, zero))
            }
            "fsqrt" | "fabs" | "ceil" | "floor" | "round" | "round_ties_even" | "trunc" | "fsin" | "fcos" | "fexp" | "fexp2" | "flog" | "flog2" | "flog10"
            | "bswap" | "bitreverse" | "ctlz" | "cttz" | "ctpop" | "fma" | "relaxed_fma" => {
                let name = match name {
                    "fabs" => name,
                    "relaxed_fma" => "fma",
                    "floor" | "fma" => name,
                    _ => name.strip_prefix('f').unwrap_or(name),
                };
                let z = if vals.len() > 2 { Some(self.in_memory(vals[2].0, vals[2].1)) } else { None };
                let of = self.l.c.t.list(&[lane]);
                for k in 0..n {
                    let all = [Some(x), y, z].into_iter().flatten().map(|p| (self.lane(p, lane, k), lane)).collect();
                    let mut v = self.numeric(name, of, all, lane);
                    if name.starts_with("ct") {
                        v = self.cast(v, U32, lane);
                    }
                    self.set_lane(out, lane, k, v);
                }
                done(self)
            }
            "minimum_number_nsz" | "maximum_number_nsz" => {
                for k in 0..n {
                    let (a, b) = (self.lane(x, lane, k), self.lane(y.unwrap(), lane, k));
                    let first = self.binary(if name.starts_with("min") { K::Lt } else { K::Gt }, a, b, lane, lane);
                    // Or `b` is no number.
                    let none = self.binary(K::Ne, b, b, lane, lane);
                    if let (Val::One(c), Val::One(d), Val::One(a), Val::One(b)) = (first, none, a, b) {
                        let c = self.bin(Bin::Or, c, d);
                        let v = self.select(c, a, b);
                        self.set_lane(out, lane, k, Val::One(v));
                    }
                }
                done(self)
            }
            // A lane that is masked out reads or writes a place of our own.
            "gather" | "scatter" | "masked_load" | "masked_store" => {
                let masked = name.starts_with("masked");
                let (mask, val) = if masked { (0, 2) } else { (2, 0) };
                let (one, n) = self.lanes(vals[val].1);
                let (mask_lane, _) = self.lanes(vals[mask].1);
                let (mask, val) = (self.in_memory(vals[mask].0, vals[mask].1), self.in_memory(vals[val].0, vals[val].1));
                let size = self.layout(one).size;
                let reads = matches!(name, "gather" | "masked_load");
                let unused = self.alloca(size, 16);
                for k in 0..n {
                    let p = if masked {
                        let Val::One(p) = vals[1].0 else { break };
                        self.offset(p, k * size)
                    } else {
                        let q = self.offset(y.unwrap(), k * 8);
                        self.load(q, I::I64)
                    };
                    let Val::One(m) = self.lane(mask, mask_lane, k) else { break };
                    let zero = self.int(self.f.ty(m), 0);
                    let c = self.cmp(Cmp::Ne, m, zero);
                    let own = self.offset(val, k * size);
                    let p = self.select(c, p, if reads { own } else { unused });
                    if reads {
                        let v = self.load_val(p, one);
                        self.set_lane(out, one, k, v);
                    } else {
                        let v = self.load_val(own, one);
                        self.store_val(p, v, one);
                    }
                }
                if reads { done(self) } else { Val::None }
            }
            "select_bitmask" => {
                let (one, n) = self.lanes(vals[1].1);
                let no = self.in_memory(vals[2].0, vals[2].1);
                for k in 0..n {
                    let q = self.offset(x, k / 8);
                    let byte = self.load(q, I::I8);
                    let bit = self.int(I::I8, 1 << (k % 8));
                    let m = self.bin(Bin::And, byte, bit);
                    let zero = self.int(I::I8, 0);
                    let c = self.cmp(Cmp::Ne, m, zero);
                    if let (Val::One(a), Val::One(b)) = (self.lane(y.unwrap(), one, k), self.lane(no, one, k)) {
                        let v = self.select(c, a, b);
                        self.set_lane(out, one, k, Val::One(v));
                    }
                }
                done(self)
            }
            "expose_provenance" | "with_exposed_provenance" => {
                self.copy(out, x, bytes);
                done(self)
            }
            _ => {
                let _ = types;
                self.problem(&format!("the intrinsic simd_{name}"));
                self.trap();
                self.anything(t)
            }
        }
    }
    fn index_of(&mut self, v: Val) -> V {
        match v {
            Val::One(i) => self.resize(i, I::I64, false),
            _ => self.word(0),
        }
    }
    /// Machine code with values in fixed registers, all of 64 bits.
    pub fn raw(&mut self, code: &[u8], ins: &[(u8, V)], outs: &[u8]) -> Vec<V> {
        let ins: Vec<(u8, V)> = ins.iter().map(|&(r, v)| (r, self.resize(v, I::I64, false))).collect();
        let slots: Vec<(u8, V)> = outs.iter().map(|&r| (r, self.alloca(8, 8))).collect();
        self.effect(Op::Raw { code: code.into(), ins: ins.into(), outs: slots.clone().into() });
        slots.into_iter().map(|(_, p)| self.load(p, I::I64)).collect()
    }
    /// Functions with a name of LLVM, which are single instructions.
    pub fn llvm(&mut self, name: &str, vals: &[(Val, Ty)], t: Ty, to: Option<V>) -> Val {
        let rest = name.strip_prefix("llvm.x86.").unwrap_or(name);
        if rest == "sse2.pause" {
            self.effect(Op::Raw { code: [0xf3, 0x90].into(), ins: [].into(), outs: [].into() });
            return Val::None;
        }
        // Code for wide vectors does this by itself.
        if rest == "llvm.prefetch.p0" || rest == "avx.vzeroupper" || rest == "avx.vzeroall" {
            return Val::None;
        }
        if rest.starts_with("sse2.mfence") || rest.starts_with("sse2.lfence") || rest.starts_with("sse.sfence") {
            self.effect(Op::Fence);
            return Val::None;
        }
        if rest == "xgetbv"
            && let Val::One(c) = vals[0].0
        {
            let r = self.raw(&[0x0f, 0x01, 0xd0], &[(1, c)], &[0, 2]);
            let by = self.word(32);
            let hi = self.bin(Bin::Shl, r[1], by);
            let low = self.word(u32::MAX as u64);
            let lo = self.bin(Bin::And, r[0], low);
            return Val::One(self.bin(Bin::Or, lo, hi));
        }
        let out = match to {
            Some(p) => p,
            None => self.temp(t),
        };
        if matches!(rest, "sse3.ldu.dq" | "avx.ldu.dq.256")
            && let Val::One(from) = vals[0].0
        {
            let size = self.layout(t).size;
            self.copy(out, from, size);
        } else if self.whole(rest, vals, t, out).or_else(|| self.x86(rest, vals, t, out)).or_else(|| self.carry(rest, vals, t, out)).is_none() {
            // Programs are told that the processor does not have these (see `lacks`).
            if !rest.contains("512")
                && !["avx10", "amx", "vaes", "aesni.aes", "vgf2p8", "vsm", "vsha", "xop", "tbm", "fma4"].iter().any(|n| rest.starts_with(n))
            {
                self.problem(&format!("the instruction {name}"));
            }
            self.trap();
            return self.anything(t);
        }
        self.load_val(out, t)
    }
}
