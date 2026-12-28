//! The optimizer: FTLC's pipeline of cheap passes over `ftl-ir`, function by function, with
//! inlining from the leaves of the call graph up.

mod apart;
mod cfg;
mod forward;
mod inline;
mod lend;
mod loops;
mod promote;
mod ranges;
mod select;
mod share;
mod simplify;
mod suspend;
mod thread;
mod unroll;
mod unswitch;
mod util;
mod vector;

use ftl_ir::*;
use inline::Info;
pub use share::OWN;
pub use suspend::{RUNS, split};

/// In the size of a function that is optimized already: no panic can leave it.
const CALM: u32 = 1 << 31;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Level {
    /// Only what pays for itself in less code to generate.
    Quick,
    Full,
}

thread_local! {
    /// What is optimized, if that is checked.
    static NAME: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
}

fn check(f: &Function, after: &str) {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if *ON.get_or_init(|| std::env::var_os("FTL_VERIFY").is_some())
        && let Err(e) = verify(f)
    {
        panic!("{}, after {after}: {e}\n{f}", NAME.take());
    }
}

fn quick(f: &mut Function, inlines: bool) {
    cfg::clean_for(f, inlines);
    check(f, "clean");
    promote::promote_for(f, inlines);
    check(f, "promote");
    util::compact(f);
    check(f, "compact");
}

/// What can be done for a new function without its module. The rest is held until all functions are
/// there, and takes a fraction of the memory after this.
pub fn prepare(f: &mut Function) {
    quick(f, true);
    f.blocks.iter_mut().for_each(Vec::shrink_to_fit);
    f.blocks.shrink_to_fit();
}

/// For programs with so many functions that memory counts.
pub fn pack(f: &Function) -> Packed {
    Packed::new(f, inline::size(f))
}

fn cleanup(f: &mut Function, m: &Module, info: &[Option<Info>]) {
    quick(f, false);
    let mut again = simplify(f, m);
    // Each of these leaves work for another round, which they share.
    let blocks = f.blocks.len();
    inline::settle_panics(f, m, info);
    check(f, "settle after simplify");
    let mut changed = f.blocks.len() != blocks;
    changed |= thread::thread(f);
    check(f, "thread");
    changed |= select::convert(f);
    check(f, "select");
    changed |= promote::promote(f);
    check(f, "second promote");
    if again || changed {
        again = simplify(f, m);
    }
    if cfg::drop_undefined(f) {
        cfg::clean(f);
        check(f, "drop undefined");
        again = true;
    }
    if ranges::ranges(f) {
        check(f, "ranges");
        again = simplify(f, m);
    }
    // One in another is known in full once that is written out.
    for _ in 0..3 {
        if !unroll::unroll(f) {
            break;
        }
        check(f, "unroll");
        promote::promote(f);
        check(f, "third promote");
        again = simplify(f, m);
    }
    if forward::forward(f, m) {
        check(f, "forward");
        again = simplify(f, m);
    }
    if loops::improve(f, m) {
        check(f, "loops");
        again = simplify(f, m);
        let apart = apart::split(f, m);
        check(f, "apart");
        if vector::vectorize(f) || apart {
            check(f, "vectorize");
            again = simplify(f, m);
        }
    }
    if again {
        simplify(f, m);
    }
    loops::sink(f);
    check(f, "sink");
}

/// Tells whether another round would find more.
fn simplify(f: &mut Function, m: &Module) -> bool {
    let again = simplify::simplify(f, m);
    check(f, "simplify");
    util::compact(f);
    cfg::clean(f);
    check(f, "clean after simplify");
    again
}

pub fn optimize(m: &mut Module, level: Level) {
    optimize_rest(m, level, &[]);
}
/// Optimizes the functions of a module that others will be added to; returns their sizes.
pub fn optimize_library(m: &mut Module) -> Vec<Option<u32>> {
    let funcs = functions(m);
    // Who else will call them is not known.
    sizes(each(m, &funcs, &everything(m), &[], false))
}
/// Optimizes the functions among these symbols, which nothing else refers to; returns the sizes of all. The
/// others are optimized already and have the sizes `done`. They stay as they are, and none is looked at that is
/// not called.
pub fn optimize_some(m: &mut Module, new: &[usize], done: &[Option<u32>]) -> Vec<Option<u32>> {
    let (funcs, data): (Vec<usize>, Vec<usize>) = new.iter().partition(|&&k| m.syms[k].def.is_function());
    sizes(each(m, &funcs, &data, done, true))
}
fn sizes(info: Vec<Option<Info>>) -> Vec<Option<u32>> {
    info.into_iter().map(|i| i.map(|i| i.size | if i.calm { CALM } else { 0 })).collect()
}
fn take(m: &mut Module, k: usize) -> (Function, bool) {
    match std::mem::replace(&mut m.syms[k].def, Def::None) {
        Def::Func(f) => (*f, false),
        Def::Packed(p) => (p.unpack(), true),
        _ => unreachable!("what is taken is a function"),
    }
}
fn functions(m: &Module) -> Vec<usize> {
    (0..m.syms.len()).filter(|&k| m.syms[k].def.is_function()).collect()
}
/// The same for a module where some functions are optimized already and have these sizes.
pub fn optimize_rest(m: &mut Module, level: Level, done: &[Option<u32>]) {
    let funcs = functions(m);
    if level == Level::Quick {
        for &k in &funcs {
            let (mut f, was_packed) = take(m, k);
            quick(&mut f, false);
            m.syms[k].def = if was_packed { Def::Packed(Box::new(pack(&f))) } else { Def::Func(Box::new(f)) };
        }
        return;
    }
    each(m, &funcs, &everything(m), done, true);
    drop_unused(m);
}

/// All symbols, for `each` to look for data among them.
fn everything(m: &Module) -> Vec<usize> {
    (0..m.syms.len()).collect()
}

/// Optimizes `funcs`, but for those that are `done`. `data` has all symbols whose data may refer to them.
fn each(m: &mut Module, funcs: &[usize], data: &[usize], done: &[Option<u32>], whole: bool) -> Vec<Option<Info>> {
    let is_done = |k: usize| done.get(k).copied().flatten();
    let known = |k: usize| is_done(k).map(|n| Info { calm: n & CALM != 0, size: n & !CALM, only_calls: None });
    let mut info: Vec<Option<Info>> = (0..m.syms.len()).map(known).collect();
    let (order, calls) = callees_first(m, funcs, data);
    for k in funcs {
        let size = || match &m.syms[*k].def {
            Def::Func(f) => inline::size(f),
            Def::Packed(p) => p.size,
            _ => unreachable!(),
        };
        let local = whole && m.syms[*k].linkage == Linkage::Local;
        info[*k] = Some(Info {
            calm: is_done(*k).is_some_and(|n| n & CALM != 0),
            size: is_done(*k).map_or_else(size, |n| n & !CALM),
            only_calls: calls[*k].filter(|_| local),
        });
    }
    let order: Vec<usize> = order.into_iter().filter(|&k| is_done(k).is_none()).collect();
    // Those of a wave call only what earlier ones have finished, except in circles, where they see
    // what was there before the wave. So the result does not depend on the number of threads.
    let threads = if order.len() < MANY { 1 } else { threads() };
    let mut open: Vec<inline::Unpacked> = (0..threads).map(|_| Default::default()).collect();
    // Functions that are the same up to the types that they are for have to be done only once: before
    // and after they are optimized.
    let mut known = [std::collections::HashMap::new(), std::collections::HashMap::new()];
    for mut wave in waves(m, &order) {
        let mut keys = keys_of(m, &wave, threads).into_iter();
        wave.retain(|&k| !merge(m, &mut info, &mut known[0], k, keys.next().unwrap()));
        let of: &Module = m;
        let made = in_order(wave.len(), &mut open, |open, k| {
            let (mut f, was_packed) = match &of.syms[wave[k]].def {
                Def::Func(f) => (Function::clone(f), false),
                Def::Packed(p) => (p.unpack_with(|s| of.real(s)), true),
                _ => unreachable!("only functions are optimized"),
            };
            let calm = one(&mut f, Sym(wave[k] as u32), of, &info, open);
            let size = inline::size(&f);
            let def = if was_packed { Def::Packed(Box::new(Packed::new(&f, size))) } else { Def::Func(Box::new(f)) };
            (def, calm, size)
        });
        for (&k, (def, calm, size)) in wave.iter().zip(made) {
            m.syms[k].def = def;
            let i = info[k].as_mut().unwrap();
            (i.calm, i.size) = (calm, size);
            open.iter_mut().for_each(|o| o.forget(Sym(k as u32)));
        }
        for (&k, key) in wave.iter().zip(keys_of(m, &wave, threads)) {
            merge(m, &mut info, &mut known[1], k, key);
        }
    }
    info
}
/// See `Packed::key`; `None` for those that have to stay.
fn keys_of(m: &Module, wave: &[usize], threads: usize) -> Vec<Option<u128>> {
    in_order(wave.len(), &mut vec![(); threads], |_, k| {
        let s = &m.syms[wave[k]];
        match &s.def {
            Def::Packed(p) if s.linkage == Linkage::Local && s.section.is_none() => Some(p.key(Sym(wave[k] as u32), |s| m.real(s))),
            _ => None,
        }
    })
}
/// Puts an earlier function in the place of this one if there is one with the same key.
fn merge(m: &mut Module, info: &mut [Option<Info>], known: &mut std::collections::HashMap<u128, usize>, k: usize, key: Option<u128>) -> bool {
    let Some(key) = key else { return false };
    let first = match known.entry(key) {
        std::collections::hash_map::Entry::Vacant(e) => {
            e.insert(k);
            return false;
        }
        std::collections::hash_map::Entry::Occupied(e) => m.real(Sym(*e.get() as u32)),
    };
    if first.idx() == k {
        return false;
    }
    m.syms[k].def = Def::Same(first);
    let calls = info[k].as_ref().and_then(|i| i.only_calls);
    let i = info[first.idx()].as_mut().unwrap();
    i.only_calls = i.only_calls.zip(calls).map(|(a, b)| a + b);
    true
}
/// From so many functions on, threads share them.
const MANY: usize = 2000;

/// Optimizes a function whose callees are finished; tells whether no panic can leave it.
fn one(f: &mut Function, itself: Sym, m: &Module, info: &[Option<Info>], open: &mut inline::Unpacked) -> bool {
    if std::env::var_os("FTL_VERIFY").is_some() {
        NAME.set(m.syms[itself.idx()].name.to_string());
        check(f, "nothing");
    }
    // One round of cleaning does for it and what is put into it.
    for _ in 0..inline::ROUNDS {
        if !inline::inline_calls(f, itself, m, info, open) {
            break;
        }
    }
    check(f, "inline");
    inline::settle_panics(f, m, info);
    check(f, "settle");
    cleanup(f, m, info);
    let leaves = inline::settle_panics(f, m, info);
    check(f, "last settle");
    f.lends = lend::lends(f, m);
    !leaves
}

/// Groups functions, which come after their callees, so that each is in a later group than the
/// callees that come before it.
fn waves(m: &Module, order: &[usize]) -> Vec<Vec<usize>> {
    let mut level = vec![0u32; m.syms.len()];
    let mut out: Vec<Vec<usize>> = vec![];
    for &k in order {
        let mut at = 0;
        // 0 for those that come later, are finished already, or are no functions.
        let mut calls = |s: Sym| at = at.max(level[s.idx()]);
        match &m.syms[k].def {
            Def::Packed(p) => p.refs().filter(|r| r.1 > 0).for_each(|r| calls(r.0)),
            Def::Func(f) => f.blocks.iter().flatten().for_each(|&v| {
                if let Op::Call { callee: Callee::Sym(s), .. } = f.inst(v).op {
                    calls(s);
                }
            }),
            _ => unreachable!("only functions are optimized"),
        }
        level[k] = at + 1;
        if out.len() <= at as usize {
            out.push(vec![]);
        }
        out[at as usize].push(k);
    }
    out
}

/// Functions in an order where callees mostly come before callers, and for each symbol the number
/// of calls to it, if it is only called.
fn callees_first(m: &Module, funcs: &[usize], data: &[usize]) -> (Vec<usize>, Vec<Option<u32>>) {
    let mut calls = vec![Some(0u32); m.syms.len()];
    let mut callees: Vec<Vec<u32>> = vec![vec![]; m.syms.len()];
    for &k in data {
        if let Def::Data(d) = &m.syms[k].def {
            d.relocs.iter().for_each(|r| calls[r.sym.idx()] = None);
        }
    }
    for &k in funcs {
        let f = match &m.syms[k].def {
            Def::Func(f) => f,
            Def::Packed(p) => {
                for (s, n, other) in p.refs() {
                    match &mut calls[s.idx()] {
                        c if other => *c = None,
                        c => c.iter_mut().for_each(|c| *c += n),
                    }
                    if n > 0 && m.syms[s.idx()].def.is_function() {
                        callees[k].push(s.0);
                    }
                }
                continue;
            }
            _ => unreachable!(),
        };
        for i in f.blocks.iter().flatten().map(|&v| f.inst(v)) {
            match i.op {
                Op::Call { callee: Callee::Sym(s), .. } => {
                    calls[s.idx()].iter_mut().for_each(|n| *n += 1);
                    if m.syms[s.idx()].def.is_function() {
                        callees[k].push(s.0);
                    }
                }
                Op::SymAddr(s) => calls[s.idx()] = None,
                _ => {}
            }
        }
    }
    let mut seen = vec![false; m.syms.len()];
    let mut order = Vec::with_capacity(funcs.len());
    let mut stack = vec![];
    for &k in funcs {
        if std::mem::replace(&mut seen[k], true) {
            continue;
        }
        stack.push((k, 0));
        while let Some((k, next)) = stack.last_mut() {
            match callees[*k].get(*next) {
                Some(&s) => {
                    *next += 1;
                    if !std::mem::replace(&mut seen[s as usize], true) {
                        stack.push((s as usize, 0));
                    }
                }
                None => {
                    order.push(*k);
                    stack.pop();
                }
            }
        }
    }
    (order, calls)
}

/// Removes local functions and data that nothing refers to any more.
fn drop_unused(m: &mut Module) {
    let used = used(m);
    for (k, s) in m.syms.iter_mut().enumerate() {
        if !used[k] {
            s.def = Def::None;
        }
    }
}
/// The symbols that others can use, with all that these refer to.
fn used(m: &Module) -> Vec<bool> {
    let mut used: Vec<bool> = m.syms.iter().map(|s| s.linkage != Linkage::Local || s.section.is_some()).collect();
    if let Some(s) = m.personality {
        used[s.idx()] = true;
    }
    let mut work: Vec<usize> = (0..used.len()).filter(|&k| used[k]).collect();
    while let Some(k) = work.pop() {
        let mut add = |s: Sym| {
            if !std::mem::replace(&mut used[s.idx()], true) {
                work.push(s.idx());
            }
        };
        match &m.syms[k].def {
            Def::Data(d) => d.relocs.iter().for_each(|r| add(r.sym)),
            Def::Func(f) => f.blocks.iter().flatten().for_each(|&v| match f.inst(v).op {
                Op::Call { callee: Callee::Sym(s), .. } | Op::SymAddr(s) | Op::TlsAddr(s) => add(s),
                _ => {}
            }),
            Def::Packed(p) => p.refs().for_each(|r| add(r.0)),
            Def::Same(s) => add(*s),
            Def::None => {}
        }
    }
    used
}
