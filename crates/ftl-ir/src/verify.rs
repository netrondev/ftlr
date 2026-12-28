use crate::*;

/// Checks structure, operand types and that every use is dominated by its definition.
pub fn verify(f: &Function) -> Result<(), String> {
    let n = f.blocks.len();
    if n == 0 {
        return Err("function without blocks".into());
    }
    if f.sig.rets.len() > 2 {
        return Err("more than two results".into());
    }
    let mut place: Vec<Option<(usize, usize)>> = vec![None; f.insts.len()];
    let mut preds: Vec<Vec<usize>> = vec![vec![]; n];
    for (b, insts) in f.blocks.iter().enumerate() {
        for (k, &v) in insts.iter().enumerate() {
            if place[v.idx()].replace((b, k)).is_some() {
                return Err(format!("{v:?} is placed twice"));
            }
            if f.inst(v).op.is_terminator() != (k + 1 == insts.len()) {
                return Err(format!("b{b}: terminator missing or not last at {v:?}"));
            }
            let mut bad = None;
            f.inst(v).op.for_each_successor(|s| match preds.get_mut(s.idx()) {
                Some(p) => {
                    if !p.contains(&b) {
                        p.push(b)
                    }
                }
                None => bad = Some(s),
            });
            if let Some(s) = bad {
                return Err(format!("{v:?} branches to missing {s:?}"));
            }
        }
        if insts.is_empty() {
            return Err(format!("b{b} is empty"));
        }
    }
    if !preds[0].is_empty() {
        return Err("the entry block has predecessors".into());
    }
    let idom = dominators(f, &preds);
    let dominates = |a: usize, mut b: usize| loop {
        if a == b {
            return true;
        }
        match idom[b] {
            Some(d) if d != b => b = d,
            _ => return false,
        }
    };
    // Once this is put into another function, its first block no longer comes before the code for
    // panics, which so may have only addresses of locals, constants and parameters from there.
    let body = match f.blocks[0].last().map(|&v| &f.inst(v).op) {
        Some(Op::Pads { body, .. }) => Some(body.idx()),
        _ => None,
    };
    let is_lost = |b: usize, x: Value| {
        let made_first = place.get(x.idx()).copied().flatten().is_some_and(|p| p.0 == 0);
        made_first
            && b != 0
            && !matches!(f.inst(x).op, Op::Alloca { .. } | Op::Const(_) | Op::SymAddr(_) | Op::Undef | Op::Param(_))
            && body.is_some_and(|x| !dominates(x, b))
    };
    for (b, insts) in f.blocks.iter().enumerate() {
        if b != 0 && idom[b].is_none() {
            continue; // unreachable
        }
        for (k, &v) in insts.iter().enumerate() {
            let i = f.inst(v);
            if let Op::Phi(inc) = &i.op {
                let mut from: Vec<usize> = inc.iter().map(|x| x.0.idx()).collect();
                let mut want = preds[b].clone();
                from.sort_unstable();
                want.sort_unstable();
                if from != want {
                    return Err(format!("{v:?}: phi inputs {from:?}, predecessors {want:?}"));
                }
                if insts[..k].iter().any(|&p| !matches!(f.inst(p).op, Op::Phi(_))) {
                    return Err(format!("{v:?}: phi after another instruction"));
                }
                for &(p, x) in inc {
                    let ok = place[x.idx()].is_some_and(|(xb, _)| dominates(xb, p.idx()));
                    if !ok && idom[p.idx()].is_some() {
                        return Err(format!("{v:?}: {x:?} does not reach the end of {p:?}"));
                    }
                    if is_lost(p.idx(), x) {
                        return Err(format!("{v:?}: the code for panics uses {x:?} from the first block"));
                    }
                }
            } else {
                let (mut bad, mut lost) = (None, None);
                i.op.for_each_operand(|x| {
                    let ok = place.get(x.idx()).copied().flatten().is_some_and(|(xb, xk)| if xb == b { xk < k } else { dominates(xb, b) });
                    if !ok || f.inst(x).ty.is_none() {
                        bad = Some(x);
                    }
                    if is_lost(b, x) {
                        lost = Some(x);
                    }
                });
                if let Some(x) = lost {
                    return Err(format!("{v:?}: the code for panics uses {x:?} from the first block"));
                }
                if let Some(x) = bad {
                    return Err(format!("{v:?}: operand {x:?} is not available"));
                }
            }
            types(f, v).map_err(|e| format!("{v:?} = {:?}: {e}", i.op))?;
        }
    }
    Ok(())
}

fn dominators(f: &Function, preds: &[Vec<usize>]) -> Vec<Option<usize>> {
    let n = f.blocks.len();
    let (mut order, mut seen) = (vec![], vec![false; n]);
    let succs = |b: usize| {
        let mut s = vec![];
        if let Some(&t) = f.blocks[b].last() {
            f.inst(t).op.for_each_successor(|x| s.push(x.idx()));
        }
        s
    };
    let mut stack = vec![(0, succs(0))];
    seen[0] = true;
    while let Some((b, s)) = stack.last_mut() {
        match s.pop() {
            Some(x) if !seen[x] => {
                seen[x] = true;
                stack.push((x, succs(x)));
            }
            Some(_) => {}
            None => {
                order.push(*b);
                stack.pop();
            }
        }
    }
    let mut post = vec![0; n];
    order.iter().enumerate().for_each(|(k, &b)| post[b] = k);
    let mut idom = vec![None; n];
    idom[0] = Some(0);
    loop {
        let mut changed = false;
        for &b in order.iter().rev().filter(|&&b| b != 0) {
            let mut new: Option<usize> = None;
            for &p in preds[b].iter().filter(|&&p| idom[p].is_some()) {
                new = Some(match new {
                    None => p,
                    Some(mut a) => {
                        let mut c = p;
                        while a != c {
                            while post[a] < post[c] {
                                a = idom[a].unwrap();
                            }
                            while post[c] < post[a] {
                                c = idom[c].unwrap();
                            }
                        }
                        a
                    }
                });
            }
            if idom[b] != new {
                idom[b] = new;
                changed = true;
            }
        }
        if !changed {
            return idom;
        }
    }
}

fn types(f: &Function, v: Value) -> Result<(), String> {
    let t = |x: Value| f.ty(x);
    let i = f.inst(v);
    let need = |ok: bool, m: &str| if ok { Ok(()) } else { Err(m.to_string()) };
    let ptr = |x: Value| need(t(x) == Ty::PTR, "address is not i64");
    let has = |want: bool| need(i.ty.is_some() == want, "result type");
    match &i.op {
        Op::Const(k) => has(true).and(need(*k == 0 || !i.ty.unwrap().is_wide(), "vector constant")),
        Op::Undef => has(true),
        Op::Vec { code, a, b } => {
            let ok = match i.ty {
                Some(r) if r.is_wide() && *code == VecOp::MOVD => !t(*a).is_xmm() && t(*a).size() >= 4 && b.is_none(),
                Some(r) if r.is_wide() => t(*a).is_wide() && b.is_none_or(|b| t(b) == r),
                Some(Ty::I32) => t(*a).is_wide() && b.is_none(),
                _ => false,
            };
            need(ok, "operand types")
        }
        Op::Param(k) => need(f.sig.params.get(*k as usize).is_some_and(|p| i.ty == Some(p.ty())), "parameter type"),
        Op::Alloca { align, .. } => need(i.ty == Some(Ty::PTR) && align.is_power_of_two(), "alloca"),
        Op::SymAddr(_) | Op::TlsAddr(_) => need(i.ty == Some(Ty::PTR), "result type"),
        Op::Load(p) | Op::AtomicLoad(p) => ptr(*p).and(has(true)),
        Op::Store { ptr: p, .. } => ptr(*p).and(has(false)),
        Op::AtomicStore { ptr: p, val, fence } => ptr(*p).and(need(!fence || !t(*val).is_xmm(), "float")).and(has(false)),
        Op::Bin(op, a, b) => {
            need(t(*a) == t(*b) && i.ty == Some(t(*a)) && t(*a).is_float() == (*op as u8 >= Bin::FAdd as u8) && !t(*a).is_wide(), "operand types")
        }
        Op::Un(op, a) => need(i.ty == Some(t(*a)) && t(*a).is_float() == (*op as u8 >= Un::FNeg as u8), "operand type"),
        Op::Cmp(op, a, b) => need(t(*a) == t(*b) && i.ty == Some(Ty::I8) && t(*a).is_float() == op.is_float(), "operand types"),
        Op::Ovf(_, a, b) => need(t(*a) == t(*b) && !t(*a).is_float() && i.ty == Some(Ty::I8), "operand types"),
        Op::Conv(c, a) => {
            let Some(to) = i.ty else { return Err("result type".into()) };
            let (from, ff, tf) = (t(*a), t(*a).is_float(), to.is_float());
            need(
                match c {
                    Conv::SExt | Conv::ZExt => !ff && !tf && from.size() < to.size(),
                    Conv::Trunc => !ff && !tf && from.size() > to.size(),
                    Conv::SIToF | Conv::UIToF => !ff && tf,
                    Conv::FToSI => ff && matches!(to, Ty::I32 | Ty::I64),
                    Conv::FToUI => ff && to == Ty::I64,
                    Conv::FExt => from == Ty::F32 && to == Ty::F64,
                    Conv::FTrunc => from == Ty::F64 && to == Ty::F32,
                    Conv::Bitcast => from.size() == to.size(),
                },
                "conversion types",
            )
        }
        Op::Select { cond, t: a, f: b } => need(t(*cond) == Ty::I8 && t(*a) == t(*b) && i.ty == Some(t(*a)), "operand types"),
        Op::Call { sig, args, callee, .. } => {
            if let Callee::Ptr(p) = callee {
                ptr(*p)?;
            }
            need(sig.rets.len() <= 2 && i.ty == sig.rets.first().copied(), "result type")?;
            need(args.len() == sig.params.len(), "argument count")?;
            need(args.iter().zip(&sig.params).all(|(&a, p)| t(a) == p.ty()), "argument types")?;
            let halves = |k: usize| sig.params.get(k) == Some(&Param::Lo128);
            need((0..args.len()).all(|k| (sig.params[k] == Param::Hi128) == (k > 0 && halves(k - 1))), "i128 halves")
        }
        Op::Hi(c) => match &f.inst(*c).op {
            Op::Call { sig, .. } => need(sig.rets.len() == 2 && i.ty == Some(sig.rets[1]), "second result"),
            Op::CmpXchg { .. } => need(i.ty == Some(Ty::I8), "success flag"),
            _ => Err("operand has one result".into()),
        },
        Op::Phi(inc) => need(inc.iter().all(|x| i.ty == Some(t(x.1))), "input types"),
        Op::MemCopy { dst, src, len } | Op::MemMove { dst, src, len } => ptr(*dst).and(ptr(*src)).and(ptr(*len)),
        Op::MemSet { dst, byte, len } => ptr(*dst).and(ptr(*len)).and(need(t(*byte) == Ty::I8, "fill byte")),
        Op::AtomicRmw { ptr: p, val, .. } => ptr(*p).and(need(i.ty == Some(t(*val)) && !t(*val).is_float(), "types")),
        Op::CmpXchg { ptr: p, expected, new } => ptr(*p).and(need(t(*expected) == t(*new) && i.ty == Some(t(*new)) && !t(*new).is_float(), "types")),
        Op::CondBr { cond, .. } => need(t(*cond) == Ty::I8, "condition is not i8"),
        Op::Switch { on, .. } => need(!t(*on).is_float(), "float switch"),
        Op::Ret(vals) | Op::Suspend { vals, .. } => need(vals.iter().map(|&x| t(x)).eq(f.sig.rets.iter().copied()), "returned types"),
        Op::Raw { outs, .. } => outs.iter().try_for_each(|o| ptr(o.1)).and(has(false)),
        Op::Mark { ptr: p, .. } => ptr(*p).and(has(false)),
        Op::NonZero(p) | Op::Gone(p) => ptr(*p).and(has(false)),
        Op::Caught => need(i.ty == Some(Ty::I64), "type"),
        Op::Resume(x) => ptr(*x).and(has(false)),
        Op::Fence | Op::Trap | Op::Br(_) | Op::Unreachable | Op::Pads { .. } => has(false),
    }
}
