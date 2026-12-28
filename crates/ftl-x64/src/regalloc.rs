//! Linear-scan register allocation over live intervals with holes, ported from FTLC's
//! `backend/regalloc.cpp`. Taken over: the active and inactive sets, copy and fixed-register
//! hints, eviction by weight per length, recoloring of spilled phis, and stack slots shared
//! between values joined by copies.
//!
//! A value that has to leave its register keeps it up to there, if that is worth it: it is stored
//! once, where it is defined, and read from its slot after the split. As its slot is always right,
//! only an edge back to where it is still in the register needs something, which is a load.

use std::cell::OnceCell;
use std::cmp::Reverse;
use std::collections::BinaryHeap;

/// Bit per register: 0 to 15 general, 16 to 31 vector.
pub type Mask = u32;
const NONE: u32 = u32::MAX;

#[derive(Clone, Copy)]
struct Range {
    from: i32,
    to: i32,
    next: u32,
}

#[derive(Clone, Copy)]
pub struct Interval {
    /// First of its ranges, which are linked in ascending order.
    first: u32,
    copies: u32,
    end: i32,
    pub weight: f32,
    /// What storing it where it is defined costs.
    pub store: f32,
    pub allowed: Mask,
    /// Takes a 32-byte slot; other values take 8 bytes.
    pub wide: bool,
    /// A register it is copied to or from, or `u8::MAX`.
    pub fixed_hint: u8,
    /// Values it would like to share a register with.
    hints: [u32; 2],
}

#[derive(Default)]
pub struct Intervals {
    pub iv: Vec<Interval>,
    ranges: Vec<Range>,
    copies: Vec<(u32, f32, u32)>,
    /// Who is read where, with the weight, from the end to the start.
    pub uses: Vec<(u32, i32, f32)>,
    /// Edges back: the start of the block they lead to, the end of the one they leave, and what
    /// something on it costs.
    pub loops: Vec<(i32, i32, f32)>,
}

impl Intervals {
    pub fn new(n: usize) -> Self {
        let empty = Interval { first: NONE, copies: NONE, end: 0, weight: 0.0, store: 0.0, allowed: 0, wide: false, fixed_hint: u8::MAX, hints: [NONE; 2] };
        Intervals { iv: vec![empty; n], ranges: Vec::with_capacity(n), copies: vec![], uses: vec![], loops: vec![] }
    }
    /// Ranges must be added from the end of the function to its start.
    pub fn add_range(&mut self, v: u32, from: i32, to: i32) {
        if from >= to {
            return;
        }
        let iv = &mut self.iv[v as usize];
        if iv.first != NONE {
            let r = &mut self.ranges[iv.first as usize];
            if r.from <= to {
                r.from = r.from.min(from);
                r.to = r.to.max(to);
                iv.end = iv.end.max(to);
                return;
            }
        } else {
            iv.end = to;
        }
        self.ranges.push(Range { from, to, next: iv.first });
        iv.first = self.ranges.len() as u32 - 1;
    }
    /// Cuts the first range to start at the definition.
    pub fn set_from(&mut self, v: u32, from: i32) {
        let iv = &self.iv[v as usize];
        if iv.first != NONE {
            self.ranges[iv.first as usize].from = from;
        }
    }
    pub fn hint(&mut self, a: u32, b: u32) {
        for (v, h) in [(a, b), (b, a)] {
            let hints = &mut self.iv[v as usize].hints;
            if !hints.contains(&h)
                && let Some(free) = hints.iter_mut().find(|h| **h == NONE)
            {
                *free = h;
            }
        }
    }
    /// Records that a phi `a` receives `b` on an edge that runs `w` times.
    pub fn copy(&mut self, a: u32, b: u32, w: f32) {
        for (v, other) in [(a, b), (b, a)] {
            self.copies.push((other, w, self.iv[v as usize].copies));
            self.iv[v as usize].copies = self.copies.len() as u32 - 1;
        }
    }
    fn copies_of(&self, v: u32) -> impl Iterator<Item = (u32, f32)> + '_ {
        let mut at = self.iv[v as usize].copies;
        std::iter::from_fn(move || {
            let &(other, w, next) = self.copies.get(at as usize)?;
            at = next;
            Some((other, w))
        })
    }
    fn ranges_from(&self, mut at: u32) -> impl Iterator<Item = (i32, i32)> + '_ {
        std::iter::from_fn(move || {
            let r = self.ranges.get(at as usize)?;
            at = r.next;
            Some((r.from, r.to))
        })
    }
    fn ranges_of(&self, v: u32) -> impl Iterator<Item = (i32, i32)> + '_ {
        self.ranges_from(self.iv[v as usize].first)
    }
    fn start(&self, v: u32) -> i32 {
        self.ranges[self.iv[v as usize].first as usize].from
    }
}

fn overlap(mut a: impl Iterator<Item = (i32, i32)>, mut b: impl Iterator<Item = (i32, i32)>) -> bool {
    let (mut x, mut y) = (a.next(), b.next());
    while let (Some(p), Some(q)) = (x, y) {
        if p.1 <= q.0 {
            x = a.next();
        } else if q.1 <= p.0 {
            y = b.next();
        } else {
            return true;
        }
    }
    false
}

pub struct Config<'a> {
    /// Registers in order of preference.
    pub order: &'a [u8],
    pub caller_saved: Mask,
    /// Positions of calls, ascending.
    pub clobbers: &'a [i32],
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Loc {
    None,
    Reg(u8),
    Slot(u32),
}

pub struct Places {
    pub loc: Vec<Loc>,
    /// The numbers of narrow and wide stack slots.
    pub slots: [u32; 2],
    pub used: Mask,
    /// Values that are in a register up to a position, and in a slot after it.
    pub splits: Vec<(u32, i32, u32)>,
    /// Start of a block, and a split value that is still in its register there; sorted.
    pub reloads: Vec<(i32, u32)>,
}

struct Loop {
    from: i32,
    to: i32,
    weight: f32,
    /// The loop around it.
    outer: u32,
}

/// The loops by their start, each inside of the one that it starts in.
fn nest(mut edges: Vec<(i32, i32, f32)>) -> Vec<Loop> {
    edges.sort_unstable_by_key(|e| e.0);
    let mut loops: Vec<Loop> = vec![];
    for (from, to, weight) in edges {
        if let Some(l) = loops.last_mut().filter(|l| l.from == from) {
            l.to = l.to.max(to);
        } else {
            loops.push(Loop { from, to, weight, outer: NONE });
        }
    }
    let mut open: Vec<u32> = vec![];
    for k in 0..loops.len() {
        while open.pop_if(|o| loops[*o as usize].to <= loops[k].from).is_some() {}
        loops[k].outer = open.last().copied().unwrap_or(NONE);
        for &o in &open {
            loops[o as usize].to = loops[o as usize].to.max(loops[k].to);
        }
        open.push(k as u32);
    }
    loops
}

/// The uses of each value in order, with the weight of each and all after it.
struct Uses {
    first: Vec<u32>,
    list: Vec<(i32, f32)>,
}
impl Uses {
    fn new(n: usize, uses: &[(u32, i32, f32)]) -> Self {
        let mut first = vec![0u32; n + 1];
        uses.iter().for_each(|u| first[u.0 as usize] += 1);
        let mut sum = 0;
        for f in &mut first {
            sum += *f;
            *f = sum;
        }
        let mut list = vec![(0, 0.0); uses.len()];
        let mut rest = vec![0f32; n];
        for &(v, at, w) in uses {
            let v = v as usize;
            first[v] -= 1;
            rest[v] += w;
            list[first[v] as usize] = (at, rest[v]);
        }
        Uses { first, list }
    }
    /// The weight of the uses after a position.
    fn after(&self, v: u32, at: i32) -> f32 {
        let list = &self.list[self.first[v as usize] as usize..self.first[v as usize + 1] as usize];
        list.get(list.partition_point(|u| u.0 <= at)).map_or(0.0, |u| u.1)
    }
}

struct Scan<'a> {
    ivs: &'a Intervals,
    cfg: &'a Config<'a>,
    reg: Vec<u8>,
    /// Weight per length: what evicting the value costs.
    density: Vec<f32>,
    /// Range that the scan has reached in each interval, and where that state ends.
    cursor: Vec<u32>,
    change: Vec<i32>,
    active: Vec<u32>,
    inactive: Vec<u32>,
    /// Earliest position where an inactive interval goes on.
    inactive_from: i32,
    spilled: Vec<u32>,
    used: Mask,
    /// The position after which each value is not in its register any more.
    end: Vec<i32>,
    split: Vec<u32>,
    uses: OnceCell<Uses>,
    loops: Vec<Loop>,
}

const NO_REG: u8 = u8::MAX;
/// Saving and restoring a register that the caller expects unchanged.
const PRESERVED_COST: f32 = 2.0;

pub fn allocate(ivs: &mut Intervals, cfg: &Config) -> Places {
    let loops = nest(std::mem::take(&mut ivs.loops));
    let ivs = &*ivs;
    let n = ivs.iv.len();
    let mut keys: Vec<u64> = Vec::with_capacity(n);
    let mut density = vec![0.0; n];
    for (v, iv) in ivs.iv.iter().enumerate() {
        if iv.first != NONE && iv.allowed != 0 {
            let len: i32 = ivs.ranges_of(v as u32).map(|(a, b)| b - a).sum();
            density[v] = iv.weight / (len as f32 * 0.5 + 25.0);
            keys.push((ivs.start(v as u32) as u64) << 32 | v as u64);
        }
    }
    keys.sort_unstable();
    let mut s = Scan {
        ivs,
        cfg,
        reg: vec![NO_REG; n],
        density,
        cursor: ivs.iv.iter().map(|i| i.first).collect(),
        change: vec![i32::MIN; n],
        active: vec![],
        inactive: vec![],
        inactive_from: i32::MAX,
        spilled: vec![],
        used: 0,
        end: ivs.iv.iter().map(|i| i.end).collect(),
        split: vec![],
        uses: OnceCell::new(),
        loops,
    };
    for &k in &keys {
        s.place(k as u32);
    }
    s.recolor(&keys);
    let mut loc: Vec<Loc> = s.reg.iter().map(|&r| if r == NO_REG { Loc::None } else { Loc::Reg(r) }).collect();
    let used = loc.iter().fold(0, |m, l| if let Loc::Reg(r) = l { m | 1 << r } else { m });
    let mut splits = vec![];
    let slots = [false, true].map(|wide| s.slots(wide, &mut loc, &mut splits));
    let mut reloads = vec![];
    for &v in &s.split {
        reloads.extend(s.around(v, s.end[v as usize]).map(|l| (l.from, v)));
    }
    reloads.sort_unstable();
    Places { loc, slots, used, splits, reloads }
}

impl Scan<'_> {
    /// The first call that a value lives across.
    fn crosses_call(&self, v: u32) -> Option<i32> {
        let c = self.cfg.clobbers;
        if c.is_empty() {
            return None;
        }
        self.ivs.ranges_of(v).find_map(|(from, to)| c.get(c.partition_point(|&p| p < from)).copied().filter(|&p| p < to))
    }
    /// The loops around a position, from the inside, that a value is live around too.
    fn around(&self, v: u32, at: i32) -> impl Iterator<Item = &Loop> {
        let start = self.ivs.start(v);
        let mut k = (self.loops.partition_point(|l| l.from < at) as u32).wrapping_sub(1);
        std::iter::from_fn(move || {
            let l = self.loops.get(k as usize)?;
            k = l.outer;
            Some(l)
        })
        .skip_while(move |l| l.to <= at)
        .take_while(move |l| l.from > start)
        .filter(move |l| l.to > at && self.ivs.ranges_of(v).any(|r| r.0 <= l.from && l.from < r.1))
    }
    /// Where a value leaves its register best if it must not have it after `at`, and the cost.
    fn best_split(&self, v: u32, at: i32) -> (f32, i32) {
        let iv = &self.ivs.iv[v as usize];
        let start = self.ivs.start(v);
        if at <= start {
            return (f32::MAX, at);
        }
        let uses = self.uses.get_or_init(|| Uses::new(self.ivs.iv.len(), &self.ivs.uses));
        let mut best = (0.0, at);
        let mut best_cost = uses.after(v, at) + self.around(v, at).map(|l| l.weight).sum::<f32>();
        for l in self.around(v, at) {
            // In front of the loop.
            let cost = uses.after(v, l.from) + self.around(v, l.from).map(|l| l.weight).sum::<f32>();
            if cost < best_cost {
                (best_cost, best.1) = (cost, l.from);
            }
        }
        best.0 = best_cost + iv.store;
        best
    }
    fn split_off(&mut self, v: u32, at: i32) {
        self.end[v as usize] = at;
        self.split.push(v);
    }
    /// Moves the cursor to `pos`; tells whether the interval covers it.
    fn covers(&mut self, v: u32, pos: i32) -> bool {
        let c = &mut self.cursor[v as usize];
        while let Some(r) = self.ivs.ranges.get(*c as usize) {
            if pos < r.to {
                self.change[v as usize] = if r.from <= pos { r.to } else { r.from };
                return r.from <= pos;
            }
            *c = r.next;
        }
        false
    }
    fn meets(&self, v: u32, cur: u32) -> bool {
        overlap(self.ivs.ranges_from(self.cursor[v as usize]), self.ivs.ranges_of(cur))
    }

    fn place(&mut self, cur: u32) {
        let ivs = self.ivs;
        let iv = &ivs.iv[cur as usize];
        let pos = ivs.start(cur);
        let mut held: Mask = 0;
        let mut k = 0;
        while k < self.active.len() {
            let v = self.active[k];
            if pos >= self.change[v as usize].min(self.end[v as usize]) {
                if self.end[v as usize] <= pos {
                    self.active.swap_remove(k);
                    continue;
                }
                if !self.covers(v, pos) {
                    self.inactive.push(v);
                    self.inactive_from = self.inactive_from.min(self.change[v as usize]);
                    self.active.swap_remove(k);
                    continue;
                }
            }
            held |= 1 << self.reg[v as usize];
            k += 1;
        }
        if self.inactive_from < iv.end {
            let (mut k, mut from) = (0, i32::MAX);
            while k < self.inactive.len() {
                let v = self.inactive[k];
                if pos >= self.change[v as usize].min(self.end[v as usize]) {
                    if self.end[v as usize] <= pos {
                        self.inactive.swap_remove(k);
                        continue;
                    }
                    if self.covers(v, pos) {
                        held |= 1 << self.reg[v as usize];
                        self.active.push(v);
                        self.inactive.swap_remove(k);
                        continue;
                    }
                }
                let r = 1 << self.reg[v as usize];
                if held & r == 0 && self.change[v as usize] < iv.end && self.meets(v, cur) {
                    held |= r;
                }
                from = from.min(self.change[v as usize]);
                k += 1;
            }
            self.inactive_from = from;
        }
        let crosses = self.crosses_call(cur);
        let allowed = iv.allowed & !if crosses.is_some() { self.cfg.caller_saved } else { 0 };
        let mut r = self.pick(cur, allowed & !held);
        if r != NO_REG && crosses.is_some() && self.used >> r & 1 == 0 && iv.weight <= PRESERVED_COST {
            r = NO_REG;
        } else if r == NO_REG {
            r = self.evict(cur, allowed, pos);
        }
        if r == NO_REG
            && let Some(call) = crosses
        {
            // Up to the first call any register will do.
            let free = iv.allowed & self.cfg.caller_saved & !held;
            if free != 0 {
                let (cost, at) = self.best_split(cur, call);
                if cost < iv.weight {
                    r = self.pick(cur, free);
                    self.split_off(cur, at);
                }
            }
        }
        if r == NO_REG {
            self.spilled.push(cur);
            return;
        }
        self.reg[cur as usize] = r;
        self.used |= 1 << r;
        self.change[cur as usize] = i32::MIN;
        self.active.push(cur);
    }

    /// A free register: the one that saves the most copies, or the first in order.
    fn pick(&self, cur: u32, free: Mask) -> u8 {
        if free == 0 {
            return NO_REG;
        }
        let iv = &self.ivs.iv[cur as usize];
        let mut score = [0f32; 32];
        let mut wanted: Mask = 0;
        let mut want = |r: u8, w: f32| {
            if r != NO_REG && free >> r & 1 != 0 {
                score[r as usize] += w;
                wanted |= 1 << r;
            }
        };
        for (h, w) in self.ivs.copies_of(cur) {
            want(self.reg[h as usize], w);
        }
        for &h in iv.hints.iter().filter(|h| **h != NONE) {
            want(self.reg[h as usize], 1.0);
            // The partner is not placed yet, but may itself end in a known register.
            want(self.ivs.iv[h as usize].fixed_hint, 0.4);
        }
        want(iv.fixed_hint, 0.9);
        let mut best = NO_REG;
        while wanted != 0 {
            let r = wanted.trailing_zeros() as u8;
            wanted &= wanted - 1;
            if best == NO_REG || score[r as usize] > score[best as usize] {
                best = r;
            }
        }
        if best != NO_REG {
            return best;
        }
        self.cfg.order.iter().copied().find(|r| free >> r & 1 != 0).unwrap_or(NO_REG)
    }

    /// Frees the register whose holders are together worth less than `cur`, if there is one.
    fn evict(&mut self, cur: u32, allowed: Mask, pos: i32) -> u8 {
        let mut cost = [0f32; 32];
        let end = self.ivs.iv[cur as usize].end;
        let holders: Vec<u32> = (self.active.iter().copied())
            .chain(self.inactive.iter().copied().filter(|&v| allowed >> self.reg[v as usize] & 1 != 0 && self.change[v as usize] < end && self.meets(v, cur)))
            .collect();
        for &v in &holders {
            cost[self.reg[v as usize] as usize] += self.leaving(v, pos).0;
        }
        let best = (self.cfg.order.iter().copied()).filter(|r| allowed >> r & 1 != 0).min_by(|&a, &b| cost[a as usize].total_cmp(&cost[b as usize]));
        let Some(best) = best.filter(|&r| cost[r as usize] < self.density[cur as usize]) else { return NO_REG };
        for v in holders {
            if self.reg[v as usize] == best {
                if let Some(at) = self.leaving(v, pos).1 {
                    self.split_off(v, at);
                } else {
                    self.reg[v as usize] = NO_REG;
                    self.spilled.push(v);
                }
            }
        }
        let (reg, end) = (&self.reg, &self.end);
        let stays = |v: &u32| reg[*v as usize] != NO_REG && end[*v as usize] > pos;
        self.active.retain(stays);
        self.inactive.retain(stays);
        best
    }
    /// What it costs, for the length won, that a value leaves its register now, and where it is
    /// split for that, if not taken from it everywhere.
    fn leaving(&self, v: u32, pos: i32) -> (f32, Option<i32>) {
        let whole = self.density[v as usize];
        let (cost, at) = self.best_split(v, pos);
        if cost >= self.ivs.iv[v as usize].weight {
            return (whole, None);
        }
        (cost / ((self.ivs.iv[v as usize].end - pos) as f32 * 0.5 + 25.0), Some(at))
    }

    /// Gives a spilled phi web member the register of a copy partner, if that stayed free.
    fn recolor(&mut self, keys: &[u64]) {
        let ivs = self.ivs;
        let mut cands: Vec<(f32, u32)> = vec![];
        for &v in &self.spilled {
            let w: f32 = ivs.copies_of(v).filter(|c| self.reg[c.0 as usize] != NO_REG).map(|c| c.1).sum();
            if w > 0.0 {
                cands.push((w, v));
            }
        }
        // Each candidate looks at every interval; keep that linear in the function's size.
        cands.sort_by(|a, b| b.0.total_cmp(&a.0));
        cands.truncate(16);
        for (_, v) in cands {
            let mut free = ivs.iv[v as usize].allowed & !if self.crosses_call(v).is_some() { self.cfg.caller_saved } else { 0 };
            free &= ivs.copies_of(v).fold(0, |m, c| match self.reg[c.0 as usize] {
                NO_REG => m,
                r => m | 1 << r,
            });
            for &k in keys {
                let x = k as u32;
                if (k >> 32) as i32 >= ivs.iv[v as usize].end || free == 0 {
                    break;
                }
                let r = self.reg[x as usize];
                if r != NO_REG && free >> r & 1 != 0 && overlap(ivs.ranges_of(x), ivs.ranges_of(v)) {
                    free &= !(1 << r);
                }
            }
            let r = self.pick(v, free);
            if r != NO_REG {
                self.reg[v as usize] = r;
            }
        }
        let reg = &self.reg;
        self.spilled.retain(|&v| reg[v as usize] == NO_REG);
    }

    /// Joins spilled values connected by copies, then packs the joined ranges into slots.
    fn slots(&self, wide: bool, loc: &mut [Loc], splits: &mut Vec<(u32, i32, u32)>) -> u32 {
        let ivs = self.ivs;
        let spilled: &Vec<u32> = &self.spilled.iter().chain(&self.split).copied().filter(|&v| ivs.iv[v as usize].wide == wide).collect();
        let mut web: Vec<u32> = vec![NONE; if spilled.is_empty() { 0 } else { ivs.iv.len() }];
        for (k, &v) in spilled.iter().enumerate() {
            web[v as usize] = k as u32;
        }
        let mut up: Vec<u32> = (0..spilled.len() as u32).collect();
        fn root(up: &mut [u32], mut k: u32) -> u32 {
            while up[k as usize] != k {
                up[k as usize] = up[up[k as usize] as usize];
                k = up[k as usize];
            }
            k
        }
        let mut copies: Vec<(f32, u32, u32)> = vec![];
        for &v in spilled {
            copies.extend(ivs.copies_of(v).filter(|c| c.0 > v && web[c.0 as usize] != NONE).map(|c| (c.1, v, c.0)));
        }
        copies.sort_by(|a, b| b.0.total_cmp(&a.0));
        let mut joined: Vec<Vec<(i32, i32)>> = vec![vec![]; if copies.is_empty() { 0 } else { spilled.len() }];
        let mut extent: Vec<(i32, i32)> = spilled.iter().map(|&v| (ivs.start(v), ivs.iv[v as usize].end)).collect();
        for (_, a, b) in copies {
            let (a, b) = (root(&mut up, web[a as usize]), root(&mut up, web[b as usize]));
            if a == b {
                continue;
            }
            for k in [a, b] {
                if joined[k as usize].is_empty() {
                    joined[k as usize] = ivs.ranges_of(spilled[k as usize]).collect();
                }
            }
            if !overlap(joined[a as usize].iter().copied(), joined[b as usize].iter().copied()) {
                let more = std::mem::take(&mut joined[b as usize]);
                joined[a as usize].extend(more);
                joined[a as usize].sort_unstable();
                up[b as usize] = a;
                let (x, y) = (extent[a as usize], extent[b as usize]);
                extent[a as usize] = (x.0.min(y.0), x.1.max(y.1));
            }
        }
        let mut roots: Vec<u32> = (0..spilled.len() as u32).filter(|&k| up[k as usize] == k).collect();
        roots.sort_unstable_by_key(|&k| (extent[k as usize].0, k));
        let mut slot = vec![0; spilled.len()];
        let mut ends: BinaryHeap<Reverse<(i32, u32)>> = BinaryHeap::new();
        let mut count = 0;
        for k in roots {
            let (from, to) = extent[k as usize];
            let s = match ends.peek() {
                Some(&Reverse((end, s))) if end <= from => {
                    ends.pop();
                    s
                }
                _ => {
                    count += 1;
                    count - 1
                }
            };
            slot[k as usize] = s;
            ends.push(Reverse((to, s)));
        }
        for (k, &v) in spilled.iter().enumerate() {
            let s = slot[root(&mut up, k as u32) as usize];
            match loc[v as usize] {
                Loc::Reg(_) => splits.push((v, self.end[v as usize], s)),
                _ => loc[v as usize] = Loc::Slot(s),
            }
        }
        count
    }
}
