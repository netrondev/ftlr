//! Which addresses a function only uses while it runs.
//!
//! Most of Rust's `&mut self` calls leave no copy of the address behind. If that is known, a local
//! that was lent to one is still the caller's own: what goes through other pointers cannot change
//! it, and neither can the calls that did not get its address.

use crate::cfg::Graph;
use ftl_ir::*;

/// The parameters of `f` that are not kept, stored or given back, as bits. The higher ones may be.
pub fn lends(f: &Function, m: &Module) -> u32 {
    let n = f.sig.params.len().min(32);
    let all = if n == 32 { u32::MAX } else { (1 << n) - 1 };
    if all == 0 {
        return 0;
    }
    let g = Graph::new(f);
    // The parameters that each value may come from.
    let mut from = vec![0u32; f.insts.len()];
    let mut kept = 0;
    // What comes round a loop is seen in the next turn.
    for _ in 0..6 {
        let mut again = false;
        for &v in g.order.iter().flat_map(|&b| &f.blocks[b as usize]) {
            let of = |x: Value| from[x.idx()];
            let mut any = 0;
            match &f.inst(v).op {
                &Op::Param(k) => any = if k < 32 { 1 << k } else { 0 },
                // These say nothing about where the address is.
                Op::Load(_) | Op::AtomicLoad(_) | Op::Cmp(..) | Op::NonZero(_) | Op::Mark { .. } | Op::MemCopy { .. } | Op::MemMove { .. } => {}
                Op::CondBr { .. } | Op::Switch { .. } => {}
                Op::Store { val, .. } | Op::AtomicStore { val, .. } => kept |= of(*val),
                Op::MemSet { byte, .. } => kept |= of(*byte),
                Op::Call { callee, sig, args, .. } => {
                    let lent = lent_to(m, callee, sig);
                    args.iter().enumerate().filter(|&(k, _)| k >= 32 || lent >> k & 1 == 0).for_each(|(_, &a)| kept |= of(a));
                    if let Callee::Ptr(p) = callee {
                        kept |= of(*p);
                    }
                }
                op if op.has_effect() => op.for_each_operand(|x| kept |= of(x)),
                op => op.for_each_operand(|x| any |= of(x)),
            }
            if from[v.idx()] | any != from[v.idx()] {
                from[v.idx()] |= any;
                again = true;
            }
        }
        if kept & all == all {
            return 0;
        }
        if !again {
            return all & !kept;
        }
    }
    0
}

/// The arguments that this callee does not keep.
pub fn lent_to(m: &Module, callee: &Callee, sig: &Sig) -> u32 {
    let Callee::Sym(s) = callee else { return 0 };
    let s = &m.syms[m.real(*s).idx()];
    if s.linkage == Linkage::Weak {
        return 0;
    }
    match &s.def {
        Def::Func(g) if g.sig == *sig => g.lends,
        Def::Packed(g) if g.has_sig(sig) => g.lends,
        Def::None if matches!(&*s.name, "memcmp" | "bcmp" | "memchr" | "strlen") => u32::MAX,
        _ => 0,
    }
}
