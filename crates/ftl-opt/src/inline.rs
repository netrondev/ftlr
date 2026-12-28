//! Inlining within a module, callees first (FTLC's `ir/inline.cpp`).

use crate::util::Subst;
use ftl_ir::*;
use std::sync::Arc;

/// Callee sizes, in instructions, up to which a call is replaced by the body.
const LIMIT: u32 = 25;
const HINT_LIMIT: u32 = 45;
const ONLY_CALL_LIMIT: u32 = 250;
/// The same in a loop, and how many times the others count in one loop, and in a loop in a loop.
const ONLY_CALL_IN_LOOP: u32 = 500;
const IN_LOOP: [u32; 2] = [2, 3];
/// How often the calls that came with a body are looked at: `Chars::next` is small, but what it
/// calls for each character is not.
pub const ROUNDS: usize = 2;
/// A caller this large takes only small callees.
const LARGE: usize = 6000;

pub fn size(f: &Function) -> u32 {
    let count = |b: &Vec<Value>| -> u32 {
        // A path that ends the program is rarely taken, and mostly a call with its arguments.
        b.iter()
            .map(|&v| match &f.inst(v).op {
                Op::Const(_) | Op::Undef | Op::Param(_) | Op::Alloca { .. } | Op::SymAddr(_) | Op::Phi(_) | Op::Hi(_) | Op::Mark { .. } | Op::NonZero(_) => 0,
                Op::Br(_) | Op::Pads { .. } | Op::Conv(Conv::Trunc | Conv::Bitcast, _) => 0,
                Op::Call { args, .. } => 2 + args.len() as u32,
                Op::MemCopy { .. } => 3,
                Op::Switch { cases, .. } => 1 + cases.len() as u32,
                _ => 1,
            })
            .sum()
    };
    let cold = after_panics(f);
    f.blocks.iter().zip(cold).filter(|b| !b.1).map(|b| count(b.0)).sum()
}

/// The blocks that only a panic leads to.
pub fn after_panics(f: &Function) -> Vec<bool> {
    let mut cold = vec![false; f.blocks.len()];
    let Some(Op::Pads { pads, .. }) = f.blocks[0].last().map(|&v| &f.inst(v).op) else { return cold };
    let mut work: Vec<Block> = pads.iter().map(|p| p.0).collect();
    while let Some(b) = work.pop() {
        if !std::mem::replace(&mut cold[b.idx()], true) {
            f.blocks[b.idx()].last().iter().for_each(|&&v| f.inst(v).op.for_each_successor(|s| work.push(s)));
        }
    }
    cold
}

/// Whether all that a block for panics does is to go on with the panic.
fn passes_on(f: &Function, mut b: Block) -> bool {
    let (mut from, mut panic) = (b, None);
    for _ in 0..8 {
        let before = panic;
        let mut next = None;
        for &v in &f.blocks[b.idx()] {
            match &f.inst(v).op {
                Op::Caught => panic = Some(v),
                Op::Phi(inputs) if before.is_some() && inputs.iter().find(|i| i.0 == from).map(|i| i.1) == before => panic = Some(v),
                Op::Mark { ptr, .. } if !is_own(&f.insts, *ptr) => return false,
                Op::Phi(_) | Op::Mark { .. } | Op::Const(_) => {}
                Op::Br(to) => next = Some(*to),
                Op::Resume(x) => return Some(*x) == panic,
                _ => return false,
            }
        }
        let Some(to) = next else { return false };
        (from, b) = (b, to);
    }
    false
}

/// Whether an address is that of a local, which only this function sees and always by this value.
/// The locals of an `async` function are parts of the future, and found by adding to its address.
fn is_own(insts: &[Inst], ptr: Value) -> bool {
    matches!(insts[ptr.idx()].op, Op::Alloca { .. })
}

/// Drops the notes in locals that nothing reads: in bytes, and words that were kept for panics.
fn drop_notes(f: &mut Function) {
    let mut read = vec![false; f.insts.len()];
    let mut any = false;
    let insts = &f.insts;
    // Where a note is, if this is one. Such a store may also be the program's own, to a variable
    // that has no other use: there is nothing in it that could have to be overwritten.
    let note = |v: Value| match insts[v.idx()].op {
        Op::Mark { ptr, .. } | Op::AtomicStore { ptr, fence: false, .. } => Some(ptr).filter(|&p| is_own(insts, p)),
        _ => None,
    };
    for &v in f.blocks.iter().flatten() {
        any |= note(v).is_some();
        match &insts[v.idx()].op {
            Op::Mark { .. } => {}
            Op::AtomicStore { val, .. } if note(v).is_some() => read[val.idx()] = true,
            op => op.for_each_operand(|x| read[x.idx()] = true),
        }
    }
    if any {
        f.blocks.iter_mut().for_each(|b| b.retain(|&v| note(v).is_none_or(|p| read[p.idx()])));
    }
}

/// Forgets the blocks for panics that no call can lead to; tells whether a panic can leave the
/// function.
pub fn settle_panics(f: &mut Function, m: &Module, info: &[Option<Info>]) -> bool {
    let entry = *f.blocks[0].last().unwrap();
    let mut pads: Vec<(Block, bool)> = match &f.inst(entry).op {
        Op::Pads { pads, .. } => pads.to_vec(),
        _ => vec![],
    };
    let mut used = vec![0u32; pads.len() + 1];
    let idle: Vec<bool> = pads.iter().map(|p| !p.1 && passes_on(f, p.0)).collect();
    for b in &f.blocks {
        for &v in b {
            let Op::Call { callee, pad, .. } = &mut f.insts[v.idx()].op else { continue };
            let calm = match callee {
                Callee::Ptr(_) => false,
                Callee::Sym(s) => match &info[s.idx()] {
                    Some(i) => i.calm,
                    None => !m.syms[s.idx()].name.starts_with("_Unwind_R"),
                },
            };
            if calm {
                *pad = 0;
            } else {
                if *pad != 0 && idle[*pad as usize - 1] {
                    *pad = 0;
                }
                used[*pad as usize] = 1;
            }
        }
    }
    drop_notes(f);
    let leaves = (1..used.len()).any(|k| used[k] != 0 && !pads[k - 1].1) || used[0] != 0;
    if pads.is_empty() || used[1..].iter().all(|&u| u == 1) {
        return leaves;
    }
    used[0] = 0;
    let mut n = 0;
    for u in &mut used[1..] {
        n += *u;
        *u *= n;
    }
    let mut k = 0;
    pads.retain(|_| {
        k += 1;
        used[k] != 0
    });
    let Op::Pads { body, .. } = f.inst(entry).op else { unreachable!() };
    let none = pads.is_empty();
    f.insts[entry.idx()].op = if none { Op::Br(body) } else { Op::Pads { body, pads: pads.into() } };
    for b in &mut f.blocks {
        if none {
            b.retain(|v| !matches!(f.insts[v.idx()].op, Op::Mark { .. }));
        }
        for &v in b.iter() {
            if let Op::Call { pad, .. } = &mut f.insts[v.idx()].op {
                *pad = used[*pad as usize];
            }
        }
    }
    crate::cfg::clean(f);
    leaves
}

pub struct Info {
    /// Whether no panic can leave it.
    pub calm: bool,
    pub size: u32,
    /// Calls to it in this module, when nothing else refers to it.
    pub only_calls: Option<u32>,
}

/// In how many loops each block is, if a call in one of them could be replaced for that.
fn depths(f: &Function, itself: Sym, m: &Module, info: &[Option<Info>], cold: &[bool]) -> Vec<u8> {
    let mut depth = vec![0u8; f.blocks.len()];
    let counts = |v: Value| match &f.inst(v).op {
        Op::Call { callee: Callee::Sym(s), args, .. } if *s != itself => {
            let g = match &m.syms[s.idx()].def {
                Def::Func(g) => g.inline,
                Def::Packed(g) => g.inline,
                _ => return false,
            };
            let i = info[s.idx()].as_ref().unwrap();
            !wants(f, g, i, args, false, 0) && wants(f, g, i, args, false, 2)
        }
        _ => false,
    };
    if crate::loops::has_loop(f) && f.blocks.iter().zip(cold).any(|(b, cold)| !cold && b.iter().any(|&v| counts(v))) {
        for l in crate::loops::Shape::new(f).loops {
            l.blocks.iter().for_each(|&b| depth[b as usize] = depth[b as usize].saturating_add(1));
        }
    }
    depth
}

fn wants(f: &Function, g: Inline, info: &Info, args: &[Value], cold: bool, depth: u8) -> bool {
    match g {
        Inline::Always => return true,
        Inline::Never => return false,
        _ => {}
    }
    if cold {
        // Such as `unreachable_unchecked`: shorter than the call.
        return info.size <= 1;
    }
    let mut limit = match g {
        Inline::Hint => HINT_LIMIT,
        _ => LIMIT,
    };
    if depth > 0 {
        limit *= IN_LOOP[(depth as usize - 1).min(1)];
    }
    // Arguments that the body can be specialized for.
    for &a in args {
        limit += match f.inst(a).op {
            Op::Const(_) => 4,
            Op::SymAddr(_) => 10,
            Op::Alloca { .. } => 10,
            _ => 1,
        };
    }
    if info.only_calls == Some(1) {
        limit = limit.max(if depth > 0 { ONLY_CALL_IN_LOOP } else { ONLY_CALL_LIMIT });
    }
    if f.insts.len() > LARGE {
        limit = limit.min(12);
    }
    info.size <= limit
}

/// Functions that were unpacked to be put in place of calls, for the next call of them.
#[derive(Default)]
pub struct Unpacked(std::collections::HashMap<Sym, Arc<Function>>);

impl Unpacked {
    fn get(&mut self, s: Sym, p: &Packed) -> Arc<Function> {
        if self.0.len() > 2000 {
            self.0.clear();
        }
        self.0.entry(s).or_insert_with(|| Arc::new(p.unpack())).clone()
    }
    pub fn forget(&mut self, s: Sym) {
        self.0.remove(&s);
    }
}
enum Body<'a> {
    Here(&'a Function),
    Opened(Arc<Function>),
}
impl Body<'_> {
    fn get(&self) -> &Function {
        match self {
            Body::Here(g) => g,
            Body::Opened(g) => g,
        }
    }
}

/// Where a panic goes on from the start of a block for panics, if it is as it was lowered: what is
/// put in place of a call brings some that are optimized.
fn way_on(f: &Function, b: Block) -> Option<(Value, Block, Block)> {
    let [_, store, go] = f.blocks[b.idx()][..] else { return None };
    match (&f.inst(store).op, &f.inst(go).op) {
        (Op::Store { ptr, .. }, &Op::Br(to)) => Some((*ptr, to, b)),
        _ => None,
    }
}

/// Whether all panics that go on from `g` have somewhere to go.
fn leads_on(f: &Function, g: &Function, pad: u32, pads: &[(Block, bool)]) -> bool {
    pad == 0 || way_on(f, pads[pad as usize - 1].0).is_some() || !g.blocks.iter().any(|b| b.last().is_some_and(|&v| matches!(g.inst(v).op, Op::Resume(_))))
}

/// Replaces the calls in `f` worth replacing, but not those of `f` itself; tells whether there were
/// any.
pub fn inline_calls(f: &mut Function, itself: Sym, m: &Module, info: &[Option<Info>], open: &mut Unpacked) -> bool {
    let n = f.blocks.len();
    let mut subst = Subst::new(f.insts.len());
    let mut locals = vec![];
    // The block that each original block now ends in.
    let mut end: Vec<u32> = (0..n as u32).collect();
    let mut seconds: Vec<(Value, Value)> = vec![];
    for &v in f.blocks.iter().flatten() {
        if let Op::Hi(c) = f.inst(v).op {
            seconds.push((c, v));
        }
    }
    seconds.sort_unstable();
    let mut any = false;
    let after = after_panics(f);
    let depth = depths(f, itself, m, info, &after);
    let mut pads: Vec<(Block, bool)> = match f.blocks[0].last().map(|&v| &f.inst(v).op) {
        Some(Op::Pads { pads, .. }) => pads.to_vec(),
        _ => vec![],
    };
    for b in 0..n {
        let insts = std::mem::take(&mut f.blocks[b]);
        let cold = insts.last().is_some_and(|&v| f.inst(v).op == Op::Unreachable) || after[b];
        let mut at = b;
        for v in insts {
            let body = match &f.inst(v).op {
                Op::Call { callee: Callee::Sym(s), sig, args, pad } if *s != itself => match &m.syms[s.idx()].def {
                    Def::Func(g) if g.sig == **sig && m.syms[s.idx()].linkage != Linkage::Weak => {
                        let i = info[s.idx()].as_ref().unwrap();
                        wants(f, g.inline, i, args, cold, depth[b]).then(|| (Body::Here(g), args.clone(), *pad))
                    }
                    Def::Packed(g) if g.has_sig(sig) && m.syms[s.idx()].linkage != Linkage::Weak => {
                        let i = info[s.idx()].as_ref().unwrap();
                        wants(f, g.inline, i, args, cold, depth[b]).then(|| (Body::Opened(open.get(*s, g)), args.clone(), *pad))
                    }
                    _ => None,
                },
                _ => None,
            };
            let body = body.filter(|(g, _, pad)| leads_on(f, g.get(), *pad, &pads));
            match body {
                Some((g, args, pad)) => {
                    let g = g.get();
                    at = splice(f, at, v, g, &args, pad, &mut pads, &mut subst, &mut locals, &seconds);
                    any = true;
                }
                None => f.blocks[at].push(v),
            }
        }
        end[b] = at as u32;
    }
    if !any {
        return false;
    }
    locals.append(&mut f.blocks[0]);
    f.blocks[0] = locals;
    if !pads.is_empty() {
        let first = *f.blocks[0].last().unwrap();
        let body = match &mut f.insts[first.idx()].op {
            Op::Br(b) => *b,
            Op::Pads { body, .. } => *body,
            _ => unreachable!("a first block that does more than lead to the next"),
        };
        f.insts[first.idx()].op = Op::Pads { body, pads: pads.into() };
    }
    for b in &f.blocks {
        for &v in b {
            f.insts[v.idx()].op.for_each_operand_mut(|x| *x = subst.find(*x));
        }
    }
    for b in &f.blocks[..n] {
        for &v in b {
            let Op::Phi(inputs) = &mut f.insts[v.idx()].op else { break };
            inputs.iter_mut().filter(|i| i.0.idx() < n).for_each(|i| i.0.0 = end[i.0.idx()]);
        }
    }
    true
}

/// Puts the body of `g` in place of `call` at the end of block `at`; returns the block after it.
#[allow(clippy::too_many_arguments)]
fn splice(
    f: &mut Function,
    at: usize,
    call: Value,
    g: &Function,
    args: &[Value],
    pad: u32,
    pads: &mut Vec<(Block, bool)>,
    subst: &mut Subst,
    locals: &mut Vec<Value>,
    seconds: &[(Value, Value)],
) -> usize {
    let (values, blocks) = (f.insts.len() as u32, f.blocks.len() as u32);
    let after = blocks as usize + g.blocks.len();
    let before = pads.len() as u32;
    f.insts.extend(g.insts.iter().map(|i| {
        let mut i = i.clone();
        i.op.for_each_operand_mut(|x| x.0 += values);
        i.op.for_each_successor_mut(|b| b.0 += blocks);
        match &mut i.op {
            Op::Phi(inputs) => inputs.iter_mut().for_each(|i| i.0.0 += blocks),
            // A panic that nothing in the callee waits for goes on here.
            Op::Call { pad: p, .. } => *p = if *p == 0 { pad } else { *p + before },
            _ => {}
        }
        i
    }));
    // The block here for panics starts by noting which one it is.
    let caught = pad != 0 && pads[pad as usize - 1].1;
    let onward = (pad != 0).then(|| way_on(f, pads[pad as usize - 1].0)).flatten();
    if let Some(Op::Pads { body, pads: more }) = g.blocks[0].last().map(|&v| &g.inst(v).op) {
        pads.extend(more.iter().map(|p| (Block(p.0.0 + blocks), p.1 || caught)));
        f.insts[g.blocks[0].last().unwrap().idx() + values as usize].op = Op::Br(Block(body.0 + blocks));
    }
    let push = |f: &mut Function, op: Op, ty: Option<Ty>| {
        f.insts.push(Inst { op, ty });
        Value(f.insts.len() as u32 - 1)
    };
    let mut returns: Vec<(Block, Box<[Value]>)> = vec![];
    for (k, b) in g.blocks.iter().enumerate() {
        let here = Block(blocks + k as u32);
        let mut out = Vec::with_capacity(b.len());
        for &v in b {
            let v = Value(v.0 + values);
            match &f.insts[v.idx()].op {
                &Op::Param(p) => match g.sig.params[p as usize] {
                    // The callee owns its copy of the bytes.
                    Param::ByVal { size, align } => {
                        let size = size as u64;
                        f.insts[v.idx()].op = Op::Alloca { size: size.next_multiple_of(16), align: align.max(8) };
                        locals.push(v);
                        let len = push(f, Op::Const(size), Some(Ty::I64));
                        let copy = push(f, Op::MemCopy { dst: v, src: args[p as usize], len }, None);
                        f.blocks[at].extend([len, copy]);
                    }
                    _ => subst.set(v, args[p as usize]),
                },
                Op::Alloca { .. } => locals.push(v),
                // The blocks for panics no longer follow the callee's first one.
                Op::Const(_) | Op::SymAddr(_) | Op::Undef if k == 0 && pads.len() as u32 > before => locals.push(v),
                &Op::Resume(x) if let Some((ptr, to, from)) = onward => {
                    f.insts[v.idx()].op = Op::Br(to);
                    // What holds where the block here starts was so from the beginning.
                    for k in 0..f.blocks[to.idx()].len() {
                        let phi = f.blocks[to.idx()][k];
                        let Op::Phi(inputs) = &mut f.insts[phi.idx()].op else { break };
                        let x = inputs.iter().find(|i| i.0 == from).expect("an input for each way into a block").1;
                        inputs.push((here, x));
                    }
                    out.extend([push(f, Op::Store { ptr, val: x }, None), v]);
                }
                Op::Ret(vals) => {
                    returns.push((here, vals.clone()));
                    f.insts[v.idx()].op = Op::Br(Block(after as u32));
                    out.push(v);
                }
                _ => out.push(v),
            }
        }
        f.blocks.push(out);
    }
    let enter = push(f, Op::Br(Block(blocks)), None);
    f.blocks[at].push(enter);
    let mut start = vec![];
    let second = g.sig.rets.get(1).map(|&ty| push(f, Op::Undef, Some(ty)));
    for (k, v) in [Some(call), second].into_iter().enumerate() {
        let (Some(v), Some(_)) = (v, g.sig.rets.get(k)) else { continue };
        match &returns[..] {
            // Never returns; what follows is unreachable.
            [] => f.insts[v.idx()].op = Op::Undef,
            [(_, vals)] => {
                subst.set(v, vals[k]);
                continue;
            }
            _ => f.insts[v.idx()].op = Op::Phi(returns.iter().map(|r| (r.0, r.1[k])).collect()),
        }
        start.push(v);
    }
    if let Some(second) = second {
        let from = seconds.partition_point(|x| x.0 < call);
        for &(_, hi) in seconds[from..].iter().take_while(|x| x.0 == call) {
            subst.set(hi, second);
            f.insts[hi.idx()].op = Op::Undef;
        }
    }
    f.blocks.push(start);
    after
}
