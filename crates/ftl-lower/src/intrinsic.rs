//! Functions that only the compiler can provide.

use ftl_ir::{Bin, Callee, Cmp, Op, Rmw, Ty as I, Un, Value as V};
use ftl_syntax::Kind as K;
use ftl_types::ty::*;

use crate::body::{F, Val};
use crate::{Abi, Item};

impl F<'_, '_> {
    pub fn intrinsic(&mut self, d: u32, l: List, vals: Vec<(Val, Ty)>, t: Ty, to: Option<V>) -> Val {
        let name = self.l.c.r.s.names.get(self.l.c.r.defs[d as usize].name).to_string();
        if let Some(n) = name.strip_prefix("simd_") {
            return self.simd(n, l, &vals, t, to);
        }
        // Of `FnAddr` and `FnPtr`: the same address as another type.
        if matches!(name.as_str(), "as_ptr" | "from_ptr") {
            return vals[0].0;
        }
        self.intrinsic_named(&name, d, l, vals, t, to)
    }
    /// One that is about numbers.
    pub fn numeric(&mut self, name: &str, l: List, vals: Vec<(Val, Ty)>, t: Ty) -> Val {
        self.intrinsic_named(name, 0, l, vals, t, None)
    }
    fn intrinsic_named(&mut self, name: &str, d: u32, l: List, vals: Vec<(Val, Ty)>, t: Ty, to: Option<V>) -> Val {
        let types = self.l.c.t.get(l).to_vec();
        let first = types.first().copied().unwrap_or(ERROR);
        let v = |k: usize| vals[k].0;
        let one = |k: usize| match vals[k].0 {
            Val::One(v) | Val::Two(v, _) | Val::Mem(v) => v,
            Val::None => V(0),
        };
        let float = |i: I| matches!(i, I::F32);
        match name {
            "size_of" => {
                let n = self.layout(first).size;
                Val::One(self.word(n))
            }
            "align_of" | "min_align_of" | "pref_align_of" => {
                let n = self.layout(first).align;
                Val::One(self.word(n as u64))
            }
            "size_of_val" | "align_of_val" => {
                let p = self.pointed(v(0), first);
                let (size, align) = self.size_of(first, p.meta);
                Val::One(if name == "size_of_val" { size } else { align })
            }
            "vtable_size" | "vtable_align" => {
                let q = self.offset(one(0), if name == "vtable_size" { 8 } else { 16 });
                Val::One(self.load(q, I::I64))
            }
            "needs_drop" => {
                let x = self.l.needs_drop(first);
                Val::One(self.int(I::I8, x as u64))
            }
            "variant_count" => {
                let n = if let Kind::Adt(d, _) = self.kind(first) { self.l.variants(d).len() } else { 0 };
                Val::One(self.word(n as u64))
            }
            "offset_of" => {
                let (Op::Const(variant), Op::Const(field)) = (self.f.inst(one(0)).op.clone(), self.f.inst(one(1)).op.clone()) else {
                    self.problem("offset_of");
                    return Val::One(self.word(0));
                };
                let l = self.layout(first);
                let at = if l.variants.is_empty() { l.fields[field as usize] } else { l.variants[variant as usize][field as usize] };
                Val::One(self.word(at))
            }
            "type_name" => {
                let s = self.l.c.full_name(first);
                let p = self.sym(Item::Bytes(s.as_bytes().into()));
                Val::Two(p, self.word(s.len() as u64))
            }
            "type_id" => {
                // The address of something that exists once for each type, and a mix of its name.
                let s = self.l.c.show(first);
                let mut h = (0xcbf29ce484222325u64, 0x9e3779b97f4a7c15u64);
                for b in s.bytes().chain(first.0.to_le_bytes()) {
                    h.0 = (h.0 ^ b as u64).wrapping_mul(0x100000001b3);
                    h.1 = (h.1.rotate_left(5) ^ h.0).wrapping_mul(0x9e3779b97f4a7c15);
                }
                // Not something that looks like an address while constants are evaluated.
                let p = match to {
                    Some(p) => p,
                    None => self.temp(t),
                };
                let (x, y) = (self.word(h.0 >> 8), self.word(h.1 >> 8));
                self.store(p, x);
                let q = self.offset(p, 8);
                self.store(q, y);
                self.load_val(p, t)
            }
            "type_id_eq" => {
                let (p, q) = (self.in_memory(v(0), vals[0].1), self.in_memory(v(1), vals[1].1));
                let r = self.same_memory(p, q, 16);
                Val::One(r)
            }
            "discriminant_value" => {
                let p = self.at_addr(one(0), first);
                let v = self.discriminant(&p);
                if let (Val::One(x), Abi::One(i)) = (v, self.layout(t).abi) { Val::One(self.resize(x, i, false)) } else { v }
            }
            "va_arg" => {
                let class = match self.layout(t).abi {
                    Abi::One(i) if i.is_float() => vec![I::F64],
                    Abi::One(_) => vec![I::I64],
                    _ => vec![I::I64; 2],
                };
                let l = self.layout(t);
                let p = self.next_argument(one(0), &class, l.size, l.align);
                self.load_val(p, t)
            }
            "forget" => Val::None,
            "write_box_via_move" => {
                // The pointer is the first part of a box.
                self.store_val(one(0), v(1), vals[1].1);
                v(0)
            }
            "transmute" | "transmute_unchecked" | "black_box" => {
                let from = vals[0].1;
                let (a, b) = (self.layout(from), self.layout(t));
                if a.abi == b.abi && a.abi != Abi::Memory {
                    return v(0);
                }
                let p = self.alloca(a.size.max(b.size), a.align.max(b.align));
                self.store_val(p, v(0), from);
                self.load_val(p, t)
            }
            "read_via_copy" | "volatile_load" | "unaligned_volatile_load" => {
                if name != "read_via_copy"
                    && let Abi::One(i) = self.layout(t).abi
                    && !i.is_float()
                {
                    return Val::One(self.emit(Op::AtomicLoad(one(0)), i));
                }
                match self.load_val(one(0), t) {
                    // The original may change.
                    Val::Mem(p) => {
                        let q = match to {
                            Some(p) => p,
                            None => self.temp(t),
                        };
                        let n = self.layout(t).size;
                        self.copy(q, p, n);
                        Val::Mem(q)
                    }
                    v => v,
                }
            }
            "write_via_move" | "volatile_store" | "unaligned_volatile_store" | "nontemporal_store" => {
                match v(1) {
                    Val::One(x) if name != "write_via_move" && !self.f.ty(x).is_float() => self.effect(Op::AtomicStore { ptr: one(0), val: x, fence: false }),
                    x => self.store_val(one(0), x, first),
                }
                Val::None
            }
            "copy_nonoverlapping" | "copy" | "volatile_copy_memory" | "volatile_copy_nonoverlapping_memory" => {
                let (src, dst) = if name.starts_with("volatile") { (one(1), one(0)) } else { (one(0), one(1)) };
                let len = self.bytes_of(first, one(2));
                self.effect(if name.ends_with("nonoverlapping") || name.ends_with("nonoverlapping_memory") {
                    Op::MemCopy { dst, src, len }
                } else {
                    Op::MemMove { dst, src, len }
                });
                Val::None
            }
            "write_bytes" | "volatile_set_memory" => {
                let len = self.bytes_of(first, one(2));
                self.effect(Op::MemSet { dst: one(0), byte: one(1), len });
                Val::None
            }
            "compare_bytes" => Val::One(self.library("memcmp", &[one(0), one(1), one(2)], Some(I::I32))),
            "raw_eq" => {
                let n = self.layout(first).size;
                Val::One(self.same_memory(one(0), one(1), n))
            }
            "offset" | "arith_offset" => {
                let to = if name == "offset" { self.l.pointee(first) } else { first };
                let n = self.bytes_of(to, one(1));
                let p = self.bin(Bin::Add, one(0), n);
                match v(0) {
                    Val::Two(_, m) => Val::Two(p, m),
                    _ => Val::One(p),
                }
            }
            "ptr_mask" => Val::One(self.bin(Bin::And, one(0), one(1))),
            "ptr_offset_from" | "ptr_offset_from_unsigned" => {
                let n = self.bin(Bin::Sub, one(0), one(1));
                let size = self.layout(first).size.max(1);
                if size == 1 {
                    return Val::One(n);
                }
                let k = self.word(size);
                Val::One(self.bin(if name == "ptr_offset_from" { Bin::SDiv } else { Bin::UDiv }, n, k))
            }
            "ptr_guaranteed_cmp" => Val::One(self.cmp(Cmp::Eq, one(0), one(1))),
            "slice_get_unchecked" => {
                // `&[T]`, `&mut [T]`, `*const [T]` or `*mut [T]`, and an index.
                let to = self.l.pointee(t);
                Val::One(self.element(one(0), one(1), to))
            }
            "aggregate_raw_ptr" => match (v(0), v(1)) {
                (Val::One(p) | Val::Two(p, _), Val::One(m)) => Val::Two(p, m),
                (p, _) => p,
            },
            "ptr_metadata" => {
                let p = self.pointed(v(0), first);
                match (p.meta, self.layout(t).abi) {
                    (Some(m), Abi::One(_)) => Val::One(m),
                    _ => Val::None,
                }
            }
            "abort" | "abort_immediate" | "breakpoint" => {
                self.trap();
                self.anything(t)
            }
            "unreachable" => {
                self.stop();
                self.anything(t)
            }
            "assume"
            | "assert_inhabited"
            | "assert_zero_valid"
            | "assert_mem_uninitialized_valid"
            | "cold_path"
            | "const_deallocate"
            | "resumable_breakpoint"
            | "codeview_annotation"
            | "atomic_singlethreadfence"
            | "va_end" => Val::None,
            n if n.starts_with("prefetch_") => Val::None,
            "atomic_fence" => {
                self.effect(Op::Fence);
                Val::None
            }
            "const_make_global" => v(0),
            "return_address" => Val::One(self.word(0)),
            "const_allocate" => {
                // With arguments this gives memory, and in the program 0 as always.
                let (s, args) = (self.l.in_const, [one(0), one(1)]);
                let sig = ftl_ir::Sig { params: vec![ftl_ir::Param::Val(I::I64); 2], rets: vec![I::I64] };
                Val::One(self.emit(Op::Call { callee: Callee::Sym(s), sig: Box::new(sig), args: args.into(), pad: 0 }, I::I64))
            }
            "overflow_checks" => Val::One(self.int(I::I8, self.l.c.r.s.checked as u64)),
            "is_val_statically_known" | "ub_checks" | "contract_checks" => Val::One(self.int(I::I8, 0)),
            "likely" | "unlikely" => v(0),
            "select_unpredictable" => {
                let p = self.temp(t);
                let (yes, no, end) = (self.new_block(), self.new_block(), self.new_block());
                self.cond_br(one(0), yes, no);
                self.at = yes;
                self.store_val(p, v(1), t);
                self.br(end);
                self.at = no;
                self.store_val(p, v(2), t);
                self.br(end);
                self.at = end;
                self.load_val(p, t)
            }
            "typed_swap_nonoverlapping" => {
                let l = self.layout(first);
                let p = self.alloca(l.size, l.align);
                self.copy(p, one(0), l.size);
                self.copy(one(0), one(1), l.size);
                self.copy(one(1), p, l.size);
                Val::None
            }
            "const_eval_select" => {
                // ARG, F, G, RET: the first function is for constants, the second for the program.
                let args = self.untuple(v(0), types[0]);
                let (yes, no, end) = (self.new_block(), self.new_block(), self.new_block());
                let s = self.l.in_const;
                let sig = ftl_ir::Sig { params: vec![], rets: vec![I::I8] };
                let c = self.emit(Op::Call { callee: Callee::Sym(s), sig: Box::new(sig), args: [].into(), pad: 0 }, I::I8);
                self.cond_br(c, yes, no);
                let out = match to {
                    Some(p) => p,
                    None => self.temp(t),
                };
                for (b, f) in [(yes, types[1]), (no, types[2])] {
                    self.at = b;
                    if let Kind::FnDef(d, l) = self.kind(f) {
                        let v = self.call_fn(d, l, args.clone(), t, Some(out));
                        self.store_val(out, v, t);
                    } else {
                        self.problem("const_eval_select");
                    }
                    self.br(end);
                }
                self.at = end;
                self.load_val(out, t)
            }
            "catch_unwind" | "try" => {
                let s = self.l.sym(Item::Try);
                self.call_value(Callee::Sym(s), [0, 1, 2].map(|k| (Val::One(one(k)), ERROR)).into(), t, None, false)
            }
            "caller_location" => Val::One(self.place_of_call()),

            // Numbers.
            "add_with_overflow" | "sub_with_overflow" | "mul_with_overflow" => {
                let op = if name.starts_with("add") {
                    Bin::Add
                } else if name.starts_with("sub") {
                    Bin::Sub
                } else {
                    Bin::Mul
                };
                let (r, o) = self.overflow(op, self.is_signed(first), v(0), v(1));
                self.tuple(vec![(r, first), (Val::One(o), BOOL)], t)
            }
            "wrapping_add" | "unchecked_add" => self.binary(K::Add, v(0), v(1), first, first),
            "wrapping_sub" | "unchecked_sub" => self.binary(K::Sub, v(0), v(1), first, first),
            "wrapping_mul" | "unchecked_mul" => self.binary(K::Mul, v(0), v(1), first, first),
            "disjoint_bitor" => self.binary(K::BitOr, v(0), v(1), first, first),
            "unchecked_shl" => self.binary(K::Shl, v(0), v(1), first, types[1]),
            "unchecked_shr" => self.binary(K::Shr, v(0), v(1), first, types[1]),
            "unchecked_div" | "exact_div" | "unchecked_rem" => {
                let signed = self.is_signed(first);
                let op = match (name == "unchecked_rem", signed) {
                    (false, true) => Bin::SDiv,
                    (false, false) => Bin::UDiv,
                    (true, true) => Bin::SRem,
                    (true, false) => Bin::URem,
                };
                match (v(0), v(1)) {
                    (Val::One(a), Val::One(b)) => Val::One(self.bin(op, a, b)),
                    (a, b) => self.wide(op, a, b),
                }
            }
            "saturating_add" | "saturating_sub" => {
                let signed = self.is_signed(first);
                let add = name == "saturating_add";
                let (r, o) = self.overflow(if add { Bin::Add } else { Bin::Sub }, signed, v(0), v(1));
                match (r, v(0)) {
                    (Val::One(r), Val::One(a)) => {
                        let i = self.f.ty(r);
                        let ones = u64::MAX >> (64 - i.bits());
                        let limit = if signed {
                            let k = self.int(i, i.bits() as u64 - 1);
                            let sign = self.bin(Bin::Sar, a, k);
                            let max = self.int(i, ones >> 1);
                            self.bin(Bin::Xor, sign, max)
                        } else {
                            self.int(i, if add { ones } else { 0 })
                        };
                        Val::One(self.select(o, limit, r))
                    }
                    (Val::Two(lo, hi), Val::Two(_, a)) => {
                        let (x, y) = if signed {
                            let k = self.word(63);
                            let sign = self.bin(Bin::Sar, a, k);
                            let (ones, max) = (self.word(u64::MAX), self.word(u64::MAX >> 1));
                            (self.bin(Bin::Xor, sign, ones), self.bin(Bin::Xor, sign, max))
                        } else {
                            let x = self.word(if add { u64::MAX } else { 0 });
                            (x, x)
                        };
                        Val::Two(self.select(o, x, lo), self.select(o, y, hi))
                    }
                    (r, _) => r,
                }
            }
            "rotate_left" | "rotate_right" => match v(0) {
                Val::One(a) => {
                    let i = self.f.ty(a);
                    let n = self.resize(one(1), i, false);
                    Val::One(self.bin(if name == "rotate_left" { Bin::Rotl } else { Bin::Rotr }, a, n))
                }
                x => {
                    let n = self.resize(one(1), I::I64, false);
                    let k = self.word(128);
                    let back = self.bin(Bin::Sub, k, n);
                    let (l, r) = if name == "rotate_left" { (n, back) } else { (back, n) };
                    let a = self.wide(Bin::Shl, x, Val::Two(l, l));
                    let b = self.wide(Bin::Shr, x, Val::Two(r, r));
                    self.wide(Bin::Or, a, b)
                }
            },
            "ctpop" | "ctlz" | "ctlz_nonzero" | "cttz" | "cttz_nonzero" => {
                let n = self.count(name, v(0));
                Val::One(self.resize(n, I::I32, false))
            }
            "bswap" => match v(0) {
                Val::One(a) if self.f.ty(a) == I::I8 => v(0),
                Val::One(a) => Val::One(self.un(Un::Bswap, a)),
                Val::Two(a, b) => Val::Two(self.un(Un::Bswap, b), self.un(Un::Bswap, a)),
                x => x,
            },
            "bitreverse" => match v(0) {
                Val::One(a) => Val::One(self.reverse(a)),
                Val::Two(a, b) => Val::Two(self.reverse(b), self.reverse(a)),
                x => x,
            },
            "three_way_compare" => {
                let more = self.binary(K::Gt, v(0), v(1), first, first);
                let less = self.binary(K::Lt, v(0), v(1), first, first);
                let (Val::One(a), Val::One(b)) = (more, less) else { return self.anything(t) };
                Val::One(self.bin(Bin::Sub, a, b))
            }

            // Floats.
            "fadd_fast" | "fadd_algebraic" => self.binary(K::Add, v(0), v(1), first, first),
            "fsub_fast" | "fsub_algebraic" => self.binary(K::Sub, v(0), v(1), first, first),
            "fmul_fast" | "fmul_algebraic" => self.binary(K::Mul, v(0), v(1), first, first),
            "fdiv_fast" | "fdiv_algebraic" => self.binary(K::Div, v(0), v(1), first, first),
            "frem_fast" | "frem_algebraic" => self.binary(K::Rem, v(0), v(1), first, first),
            "float_to_int_unchecked" => self.cast(v(0), first, t),
            "sqrt" => Val::One(self.un(Un::FSqrt, one(0))),
            "fabs" => Val::One(self.un(Un::FAbs, one(0))),
            "sin" | "cos" | "exp" | "exp2" | "log" | "log10" | "log2" | "floor" | "ceil" | "trunc" | "round" | "round_ties_even" | "powf" | "fma"
            | "fmuladd" | "copysign" => {
                let i = self.f.ty(one(0));
                let base = match name {
                    "round_ties_even" => "rint",
                    "powf" => "pow",
                    "fmuladd" => "fma",
                    n => n,
                };
                let args: Vec<V> = (0..vals.len()).map(one).collect();
                let name = format!("{base}{}", if float(i) { "f" } else { "" });
                Val::One(self.library(&name, &args, Some(i)))
            }
            "powi" | "scalbn" => {
                let i = self.f.ty(one(0));
                let name = match (name, float(i)) {
                    ("powi", true) => "__powisf2",
                    ("powi", false) => "__powidf2",
                    (_, true) => "scalbnf",
                    _ => "scalbn",
                };
                Val::One(self.library(name, &[one(0), one(1)], Some(i)))
            }

            n if n.starts_with("atomic_") => self.atomic(&n[7..], first, &vals, t),
            _ if self.l.has_body(d) => {
                let s = self.l.sym(Item::Fn(d, l));
                self.call_value(Callee::Sym(s), vals, t, to, false)
            }
            _ => {
                self.problem(&format!("the intrinsic {name}"));
                self.trap();
                self.anything(t)
            }
        }
    }
    /// The size of `n` values.
    fn bytes_of(&mut self, t: Ty, n: V) -> V {
        let size = self.layout(t).size;
        if size == 1 {
            return n;
        }
        let k = self.word(size);
        self.bin(Bin::Mul, n, k)
    }
    fn same_memory(&mut self, p: V, q: V, n: u64) -> V {
        if let 1 | 2 | 4 | 8 = n {
            let i = crate::pattern::tag_ty(n as u32);
            let (a, b) = (self.load(p, i), self.load(q, i));
            return self.cmp(Cmp::Eq, a, b);
        }
        let n = self.word(n);
        let r = self.library("memcmp", &[p, q, n], Some(I::I32));
        let zero = self.int(I::I32, 0);
        self.cmp(Cmp::Eq, r, zero)
    }
    fn count(&mut self, name: &str, v: Val) -> V {
        match v {
            Val::One(a) => {
                let i = self.f.ty(a);
                if i.size() >= 4 {
                    let op = if name == "ctpop" {
                        Un::Popcnt
                    } else if name.starts_with("ctlz") {
                        Un::Clz
                    } else {
                        Un::Ctz
                    };
                    return self.un(op, a);
                }
                let wide = self.resize(a, I::I32, false);
                if name.starts_with("cttz") {
                    // A bit above the value stops the count.
                    let top = self.int(I::I32, 1 << i.bits());
                    let x = self.bin(Bin::Or, wide, top);
                    return self.un(Un::Ctz, x);
                }
                if name == "ctpop" {
                    return self.un(Un::Popcnt, wide);
                }
                let n = self.un(Un::Clz, wide);
                let less = self.int(I::I32, 32 - i.bits() as u64);
                self.bin(Bin::Sub, n, less)
            }
            Val::Two(lo, hi) => {
                let a = self.count(name, Val::One(lo));
                let b = self.count(name, Val::One(hi));
                if name == "ctpop" {
                    return self.bin(Bin::Add, a, b);
                }
                let zero = self.word(0);
                let k = self.word(64);
                let (near, far, first) = if name.starts_with("ctlz") { (hi, a, b) } else { (lo, b, a) };
                let none = self.cmp(Cmp::Eq, near, zero);
                let far = self.bin(Bin::Add, far, k);
                self.select(none, far, first)
            }
            _ => self.word(0),
        }
    }
    fn reverse(&mut self, a: V) -> V {
        let i = self.f.ty(a);
        let mut x = if i == I::I8 { a } else { self.un(Un::Bswap, a) };
        for (mask, n) in [(0x0f0f0f0f0f0f0f0fu64, 4u64), (0x3333333333333333, 2), (0x5555555555555555, 1)] {
            let m = self.int(i, mask & (u64::MAX >> (64 - i.bits())));
            let n = self.int(i, n);
            let high = self.bin(Bin::Shr, x, n);
            let high = self.bin(Bin::And, high, m);
            let low = self.bin(Bin::And, x, m);
            let low = self.bin(Bin::Shl, low, n);
            x = self.bin(Bin::Or, high, low);
        }
        x
    }
    fn atomic(&mut self, name: &str, first: Ty, vals: &[(Val, Ty)], t: Ty) -> Val {
        let one = |k: usize| match vals[k].0 {
            Val::One(v) | Val::Two(v, _) => v,
            _ => V(0),
        };
        let Abi::One(i) = self.layout(first).abi else {
            self.problem("an atomic operation on more than 8 bytes");
            self.trap();
            return self.anything(t);
        };
        // Floats and pointers are only bits.
        let p = one(0);
        let op = match name {
            "load" => return Val::One(self.emit(Op::AtomicLoad(p), i)),
            "store" => {
                self.effect(Op::AtomicStore { ptr: p, val: one(1), fence: true });
                return Val::None;
            }
            "cxchg" | "cxchgweak" => {
                let r = self.emit(Op::CmpXchg { ptr: p, expected: one(1), new: one(2) }, i);
                let ok = self.emit(Op::Hi(r), I::I8);
                return self.tuple(vec![(Val::One(r), first), (Val::One(ok), BOOL)], t);
            }
            "xchg" => Rmw::Xchg,
            "xadd" => Rmw::Add,
            "xsub" => Rmw::Sub,
            "and" => Rmw::And,
            "nand" => Rmw::Nand,
            "or" => Rmw::Or,
            "xor" => Rmw::Xor,
            "max" => Rmw::SMax,
            "min" => Rmw::SMin,
            "umax" => Rmw::UMax,
            "umin" => Rmw::UMin,
            _ => {
                self.problem(&format!("the atomic operation {name}"));
                return self.anything(t);
            }
        };
        let val = one(1);
        let val = if self.f.ty(val) != i { self.resize(val, i, false) } else { val };
        Val::One(self.emit(Op::AtomicRmw { op, ptr: p, val }, i))
    }
}
