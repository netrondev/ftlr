//! Which memory of a future can be in the same place of its frame, as what it waits for first and
//! what it waits for next. Futures are in each other, so without this their size grows with the
//! product of how many each has, and not with the largest of them.
//!
//! Memory is taken from the first use on until an `Op::Gone`, or until the future waits and does not
//! list it. Addresses that went elsewhere need no attention: who made the code knows until when
//! something may be behind them. Blocks that run after a panic only look at what was taken then.

use ftl_ir::*;

use crate::cfg::{Graph, last};

/// Up to this size memory has a place of its own. It may be a flag, which has a value all the time.
pub const OWN: u64 = 0;
/// More than these are not compared, but have places of their own.
const AT_MOST: usize = 4096;
const NONE: u32 = u32::MAX;

/// The blocks that run after a panic.
pub fn landed(f: &Function) -> Vec<bool> {
    let mut is = vec![false; f.blocks.len()];
    if let Op::Pads { pads, .. } = last(f, 0) {
        let mut work: Vec<Block> = pads.iter().map(|p| p.0).collect();
        while let Some(b) = work.pop() {
            if !std::mem::replace(&mut is[b.idx()], true) {
                last(f, b.0).for_each_successor(|s| work.push(s));
            }
        }
    }
    is
}

/// The memory that each address is in, by the number of the instruction that gives it.
fn roots(f: &Function) -> Vec<u32> {
    let mut root = vec![NONE; f.insts.len()];
    // Operands may have larger numbers, but hardly ever do.
    for _ in 0..4 {
        let mut same = true;
        for k in 0..f.insts.len() {
            let r = match f.insts[k].op {
                Op::Alloca { .. } => k as u32,
                Op::Bin(Bin::Add, a, b) if root[b.idx()] == NONE => root[a.idx()],
                Op::Bin(Bin::Add, _, b) => root[b.idx()],
                Op::Bin(Bin::Sub, a, _) => root[a.idx()],
                _ => NONE,
            };
            same &= root[k] == r;
            root[k] = r;
        }
        if same {
            break;
        }
    }
    root
}

/// Drops each `Gone` that is followed by a use after all. It has to come first, while the
/// instructions have their numbers in the order in which they were made: what is made once is used
/// in this order, also in a loop.
pub fn settle(f: &mut Function) {
    let root = roots(f);
    let landed = landed(f);
    let mut used = vec![0; f.insts.len()];
    for (_, list) in f.blocks.iter().enumerate().filter(|b| !landed[b.0]) {
        for v in list {
            let op = &f.inst(*v).op;
            if !matches!(op, Op::Gone(_)) {
                op.for_each_operand(|x| {
                    if root[x.idx()] != NONE {
                        let last = &mut used[root[x.idx()] as usize];
                        *last = v.0.max(*last);
                    }
                });
            }
        }
    }
    // Some memory turned out to be needless.
    let mut there = vec![false; f.insts.len()];
    f.blocks[0].iter().for_each(|v| there[v.idx()] = true);
    let Function { blocks, insts, .. } = f;
    for b in blocks {
        b.retain(|v| !matches!(insts[v.idx()].op, Op::Gone(p) if used[p.idx()] > v.0 || !there[p.idx()]));
    }
}

/// Bits for each of some rows.
struct Rows {
    words: usize,
    bits: Vec<u64>,
}
impl Rows {
    fn new(rows: usize, n: usize) -> Rows {
        let words = n.div_ceil(64);
        Rows { words, bits: vec![0; rows * words] }
    }
    fn row(&self, k: usize) -> &[u64] {
        &self.bits[k * self.words..(k + 1) * self.words]
    }
    fn row_mut(&mut self, k: usize) -> &mut [u64] {
        &mut self.bits[k * self.words..(k + 1) * self.words]
    }
}
fn set(row: &mut [u64], k: u32) {
    row[k as usize / 64] |= 1 << (k % 64);
}
fn has(row: &[u64], k: usize) -> bool {
    row[k / 64] >> (k % 64) & 1 != 0
}

/// What a flag is set to when a future goes on.
#[derive(Clone)]
pub struct Flag {
    pub at: Value,
    pub on: bool,
    pub mark: bool,
}

/// Flags whose value is known at each place where the future waits, as that says how far it is. They
/// are taken out of `frame`; gives for each place in `waits` those that are read afterwards, and
/// whether they are set, unless they are marks, which are off at the start of each call.
pub fn known_flags(f: &Function, frame: &mut Vec<Value>, waits: &[Block]) -> Vec<Vec<Flag>> {
    let mut number = vec![NONE; f.insts.len()];
    let flags: Vec<Value> = frame.iter().copied().filter(|v| matches!(f.inst(*v).op, Op::Alloca { size: 1, .. })).collect();
    flags.iter().enumerate().for_each(|(k, v)| number[v.idx()] = k as u32);
    let starts = |p: Value| f.blocks[0].iter().any(|v| matches!(f.inst(*v).op, Op::Mark { ptr, on: false } if ptr == p));
    let mut marks = vec![false; flags.len()];
    // Whoever has the address may do anything.
    for v in f.blocks.iter().flatten() {
        match &f.inst(*v).op {
            Op::Load(_) if f.ty(*v) == Ty::I8 => {}
            Op::Mark { ptr, .. } => {
                let k = number[ptr.idx()];
                if k != NONE && !std::mem::replace(&mut marks[k as usize], true) && !starts(*ptr) {
                    number[ptr.idx()] = NONE;
                }
            }
            Op::Store { val, .. } if f.ty(*val) == Ty::I8 => number[val.idx()] = NONE,
            Op::Suspend { .. } | Op::Gone(_) => {}
            op => op.for_each_operand(|x| number[x.idx()] = NONE),
        }
    }
    // Code for panics may come next at any time, and looks at marks alone.
    for (b, _) in landed(f).iter().enumerate().filter(|b| *b.1) {
        for v in &f.blocks[b] {
            f.inst(*v).op.for_each_operand(|x| {
                if number[x.idx()] != NONE && !marks[number[x.idx()] as usize] {
                    number[x.idx()] = NONE;
                }
            });
        }
    }
    let n = flags.len();
    let mut found = vec![vec![]; waits.len()];
    if flags.iter().all(|v| number[v.idx()] == NONE) {
        return found;
    }
    let (g, count) = (Graph::new(f), f.blocks.len());
    // Whether each may be 0 at the start of a block, and whether it may be something else.
    let mut may = [Rows::new(count, n), Rows::new(count, n)];
    let words = may[0].words;
    let clear = |row: &mut [u64], k: u32| row[k as usize / 64] &= !(1 << (k % 64));
    let follow = |b: u32, now: &mut [Vec<u64>; 2]| {
        for v in &f.blocks[b as usize] {
            let (ptr, (off, on)) = match f.inst(*v).op {
                Op::Mark { ptr, on } => (ptr, (!on, on)),
                Op::Store { ptr, val } => match f.inst(val).op {
                    Op::Const(0) => (ptr, (true, false)),
                    Op::Const(1) => (ptr, (false, true)),
                    _ => (ptr, (true, true)),
                },
                _ => continue,
            };
            let k = number[ptr.idx()];
            if k != NONE {
                for (row, is) in now.iter_mut().zip([off, on]) {
                    if is { set(row, k) } else { clear(row, k) }
                }
            }
        }
    };
    let mut waiting = vec![true; count];
    let mut now = [vec![0; words], vec![0; words]];
    let mut again = true;
    while std::mem::take(&mut again) {
        for &b in &g.order {
            if !std::mem::replace(&mut waiting[b as usize], false) {
                continue;
            }
            now.iter_mut().zip(&may).for_each(|(x, y)| x.copy_from_slice(y.row(b as usize)));
            follow(b, &mut now);
            // Not all branches on constants are gone by now.
            let only = match last(f, b) {
                Op::CondBr { cond, t, f: no } => match f.inst(*cond).op {
                    Op::Const(k) => Some(if k != 0 { *t } else { *no }),
                    _ => None,
                },
                _ => None,
            };
            last(f, b).for_each_successor(|s| {
                if only.is_some_and(|o| o != s) {
                    return;
                }
                let mut more = false;
                for (to, from) in may.iter_mut().zip(&now) {
                    to.row_mut(s.idx()).iter_mut().zip(from).for_each(|(x, y)| {
                        more |= y & !*x != 0;
                        *x |= y;
                    });
                }
                if more {
                    waiting[s.idx()] = true;
                    again = true;
                }
            });
        }
    }
    // Which are read before they are written again.
    let mut read = Rows::new(count, n);
    let mut again = true;
    while std::mem::take(&mut again) {
        for &b in g.order.iter().rev() {
            let mut later = vec![0; words];
            last(f, b).for_each_successor(|s| later.iter_mut().zip(read.row(s.idx())).for_each(|(x, y)| *x |= y));
            for v in f.blocks[b as usize].iter().rev() {
                match f.inst(*v).op {
                    Op::Load(p) if number[p.idx()] != NONE => set(&mut later, number[p.idx()]),
                    Op::Store { ptr, .. } if number[ptr.idx()] != NONE => clear(&mut later, number[ptr.idx()]),
                    _ => {}
                }
            }
            if read.row(b as usize) != later {
                read.row_mut(b as usize).copy_from_slice(&later);
                again = true;
            }
        }
    }
    let at: Vec<([Vec<u64>; 2], Vec<u64>)> = waits
        .iter()
        .map(|b| {
            now.iter_mut().zip(&may).for_each(|(x, y)| x.copy_from_slice(y.row(b.idx())));
            follow(b.0, &mut now);
            let mut later = vec![0; words];
            last(f, b.0).for_each_successor(|s| later.iter_mut().zip(read.row(s.idx())).for_each(|(x, y)| *x |= y));
            (now.clone(), later)
        })
        .collect();
    for (k, &v) in flags.iter().enumerate() {
        let read = |later: &[u64]| marks[k] || has(later, k);
        if number[v.idx()] == NONE || at.iter().any(|(now, later)| read(later) && has(&now[0], k) && has(&now[1], k)) {
            continue;
        }
        frame.retain(|x| *x != v);
        for ((now, later), out) in at.iter().zip(&mut found) {
            let on = has(&now[1], k);
            if marks[k] && on || !marks[k] && read(later) {
                out.push(Flag { at: v, on, mark: marks[k] });
            }
        }
    }
    found
}

/// Memory whose place others may have at another time, and which of these are needed together.
pub struct Shared {
    pub which: Vec<Value>,
    /// Which of these ever have a value while the future waits. The others need no place.
    kept: Rows,
    together: Rows,
}

enum Event {
    /// From here to there in the list of what is used.
    Use(u32, u32),
    Gone(u32),
    /// The number of the row with what is still needed.
    Wait(u32),
}

impl Shared {
    /// Looks at the memory in `frame`, and removes the notes.
    pub fn new(f: &mut Function, frame: &[Value]) -> Shared {
        let root = roots(f);
        let mut number = vec![NONE; f.insts.len()];
        let mut which: Vec<Value> = frame.iter().copied().filter(|v| matches!(f.inst(*v).op, Op::Alloca { size, .. } if size > OWN)).collect();
        // What has a value from the start keeps its place.
        for v in &f.blocks[0] {
            f.inst(*v).op.for_each_operand(|x| {
                if root[x.idx()] != NONE {
                    number[root[x.idx()] as usize] = 0;
                }
            });
        }
        for i in &f.insts {
            if let Op::Mark { ptr, .. } | Op::AtomicStore { ptr, .. } = i.op
                && root[ptr.idx()] != NONE
            {
                number[root[ptr.idx()] as usize] = 0;
            }
        }
        which.retain(|v| number[v.idx()] == NONE);
        which.sort_by_key(|v| if let Op::Alloca { size, .. } = f.inst(*v).op { std::cmp::Reverse(size) } else { unreachable!() });
        which.truncate(AT_MOST);
        number.fill(NONE);
        which.iter().enumerate().for_each(|(k, v)| number[v.idx()] = k as u32);

        let n = which.len();
        let landed = landed(f);
        let waits = f.blocks.iter().filter(|b| matches!(b.last(), Some(v) if matches!(f.inst(*v).op, Op::Suspend { .. }))).count();
        let mut needed = Rows::new(waits, n);
        let (mut events, mut used): (Vec<Vec<Event>>, Vec<u32>) = (vec![], vec![]);
        let mut wait = 0;
        for (b, list) in f.blocks.iter().enumerate() {
            let mut of = vec![];
            for v in list.iter().filter(|_| n > 0 && b > 0 && !landed[b]) {
                let op = &f.inst(*v).op;
                let from = used.len() as u32;
                match op {
                    Op::Gone(p) => {
                        of.extend(Some(number[p.idx()]).filter(|&k| k != NONE).map(Event::Gone));
                        continue;
                    }
                    Op::Suspend { live, .. } => {
                        live.iter().map(|x| number[x.idx()]).filter(|&k| k != NONE).for_each(|k| set(needed.row_mut(wait), k));
                        of.push(Event::Wait(wait as u32));
                        wait += 1;
                        continue;
                    }
                    _ => {}
                }
                op.for_each_operand(|x| {
                    if root[x.idx()] != NONE && number[root[x.idx()] as usize] != NONE {
                        used.push(number[root[x.idx()] as usize]);
                    }
                });
                if used.len() as u32 > from {
                    of.push(Event::Use(from, used.len() as u32));
                }
            }
            events.push(of);
        }
        let mut together = Rows::new(n, n);
        let mut kept = Rows::new(1, n);
        if n > 0 {
            let g = Graph::new(f);
            let follow = |b: usize, now: &mut [u64], mut seen: Option<(&mut Rows, &mut Rows)>| {
                for e in &events[b] {
                    match *e {
                        Event::Use(from, to) => {
                            let list = &used[from as usize..to as usize];
                            list.iter().for_each(|&k| set(now, k));
                            if let Some((rows, _)) = &mut seen {
                                for &k in list {
                                    rows.row_mut(k as usize).iter_mut().zip(&*now).for_each(|(x, y)| *x |= y);
                                }
                            }
                        }
                        Event::Gone(k) => now[k as usize / 64] &= !(1 << (k % 64)),
                        Event::Wait(k) => {
                            now.iter_mut().zip(needed.row(k as usize)).for_each(|(x, y)| *x &= y);
                            if let Some((_, kept)) = &mut seen {
                                kept.row_mut(0).iter_mut().zip(&*now).for_each(|(x, y)| *x |= y);
                            }
                        }
                    }
                }
            };
            let mut before = Rows::new(f.blocks.len(), n);
            let mut waiting = vec![true; f.blocks.len()];
            let mut now = vec![0; before.words];
            let mut again = true;
            while std::mem::take(&mut again) {
                for &b in &g.order {
                    if !std::mem::replace(&mut waiting[b as usize], false) {
                        continue;
                    }
                    now.copy_from_slice(before.row(b as usize));
                    follow(b as usize, &mut now, None);
                    last(f, b).for_each_successor(|s| {
                        let mut more = false;
                        before.row_mut(s.idx()).iter_mut().zip(&now).for_each(|(x, y)| {
                            more |= y & !*x != 0;
                            *x |= y;
                        });
                        if more {
                            waiting[s.idx()] = true;
                            again = true;
                        }
                    });
                }
            }
            for &b in &g.order {
                now.copy_from_slice(before.row(b as usize));
                follow(b as usize, &mut now, Some((&mut together, &mut kept)));
            }
        }
        let Function { blocks, insts, .. } = f;
        blocks.iter_mut().for_each(|b| b.retain(|v| !matches!(insts[v.idx()].op, Op::Gone(_))));
        Shared { which, kept, together }
    }
    /// What only has a value between two places to wait.
    pub fn needless(&self) -> impl Iterator<Item = Value> {
        self.which.iter().enumerate().filter(|(k, _)| !has(self.kept.row(0), *k)).map(|(_, v)| *v)
    }
    /// Gives each that needs one its place after `from`, and also where all of them end.
    pub fn places(&self, f: &Function, from: u64) -> (Vec<Option<u64>>, u64) {
        let mut places: Vec<Option<u64>> = vec![];
        let mut taken: Vec<(u64, u64)> = vec![];
        let mut end = from;
        // The largest come first.
        for (k, v) in self.which.iter().enumerate() {
            let Op::Alloca { size, align } = f.inst(*v).op else { unreachable!() };
            if !has(self.kept.row(0), k) {
                places.push(None);
                continue;
            }
            taken.clear();
            for (j, at) in places.iter().enumerate().filter_map(|(j, p)| Some((j, (*p)?))) {
                if has(self.together.row(k), j) || has(self.together.row(j), k) {
                    let Op::Alloca { size, .. } = f.inst(self.which[j]).op else { unreachable!() };
                    taken.push((at, at + size));
                }
            }
            taken.sort_unstable();
            let mut at = from.next_multiple_of(align as u64);
            for &(a, b) in &taken {
                if at + size <= a {
                    break;
                }
                at = at.max(b.next_multiple_of(align as u64));
            }
            places.push(Some(at));
            end = end.max(at + size);
        }
        (places, end)
    }
}
