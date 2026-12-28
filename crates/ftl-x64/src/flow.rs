//! Block order, loop depths and liveness; ported from FTLC's `backend/flowgraph.*` and
//! `backend/liveness.h`.

use ftl_ir::*;

pub struct Flow {
    /// Reachable blocks in the order they are emitted.
    pub order: Vec<u32>,
    pub depth: Vec<u8>,
    pred_at: Vec<u32>,
    pred: Vec<u32>,
}

pub fn successors(f: &Function, b: u32) -> impl Iterator<Item = u32> + '_ {
    let last = f.blocks[b as usize].last().map(|&v| &f.inst(v).op);
    let mut pads: &[(Block, bool)] = &[];
    let (cases, fixed): (&[(u64, Block)], [Option<Block>; 2]) = match last {
        Some(Op::Pads { body, pads: p }) => {
            pads = p;
            (&[], [None, Some(*body)])
        }
        Some(&Op::Br(t)) => (&[], [Some(t), None]),
        Some(&Op::CondBr { t, f: e, .. }) => (&[], [Some(t), Some(e)]),
        Some(Op::Switch { cases, default, .. }) => (cases, [None, Some(*default)]),
        _ => (&[], [None, None]),
    };
    pads.iter().map(|p| p.0).chain(cases.iter().map(|c| c.1)).chain(fixed.into_iter().flatten()).map(|b| b.0)
}

/// Reverse postorder, calling `back` for each edge to a block that is still open. Of a block's
/// successors, the one with the highest `rank` is placed right after it.
fn walk(f: &Function, rank: impl Fn(u32) -> u8, mut back: impl FnMut(u32, u32)) -> Vec<u32> {
    const OPEN: u8 = 1;
    let mut state = vec![0u8; f.blocks.len()];
    let mut order = Vec::with_capacity(f.blocks.len());
    // `todo` holds the successors still to visit of every open block, the next one last.
    let (mut open, mut todo): (Vec<(u32, usize)>, Vec<u32>) = (vec![], vec![]);
    let enter = |b: u32, open: &mut Vec<(u32, usize)>, todo: &mut Vec<u32>| {
        let from = todo.len();
        open.push((b, from));
        todo.extend(successors(f, b));
        if todo.len() - from > 1 {
            todo[from..].sort_by_key(|&s| std::cmp::Reverse(rank(s)));
        }
    };
    state[0] = OPEN;
    enter(0, &mut open, &mut todo);
    while let Some(&(b, from)) = open.last() {
        if todo.len() == from {
            state[b as usize] = OPEN + 1;
            order.push(b);
            open.pop();
            continue;
        }
        let s = todo.pop().unwrap();
        match state[s as usize] {
            0 => {
                state[s as usize] = OPEN;
                enter(s, &mut open, &mut todo);
            }
            OPEN => back(b, s),
            _ => {}
        }
    }
    order.reverse();
    order
}

impl Flow {
    pub fn new(f: &Function) -> Flow {
        let n = f.blocks.len();
        let cold = |b: u32| {
            let b = &f.blocks[b as usize];
            matches!(b.last().map(|&v| &f.inst(v).op), Some(Op::Unreachable)) || matches!(b.first().map(|&v| &f.inst(v).op), Some(Op::Caught))
        };
        let mut loops: Vec<(u32, u32)> = vec![];
        let mut order = walk(f, |b| !cold(b) as u8, |from, head| loops.push((head, from)));
        let mut pred_at = vec![0u32; n + 1];
        let count: usize = order.iter().map(|&b| successors(f, b).inspect(|&s| pred_at[s as usize + 1] += 1).count()).sum();
        (0..n).for_each(|b| pred_at[b + 1] += pred_at[b]);
        let (mut pred, mut next) = (vec![0; count], pred_at.clone());
        for &b in &order {
            for s in successors(f, b) {
                pred[next[s as usize] as usize] = b;
                next[s as usize] += 1;
            }
        }
        let mut flow = Flow { order: vec![], depth: vec![0; n], pred_at, pred };
        if !loops.is_empty() {
            loops.sort_unstable();
            let mut seen = vec![u32::MAX; n];
            let mut work = vec![];
            for (k, &(head, from)) in loops.iter().enumerate() {
                if k == 0 || loops[k - 1].0 != head {
                    flow.depth[head as usize] = flow.depth[head as usize].saturating_add(1);
                    seen[head as usize] = head;
                }
                work.push(from);
                while let Some(b) = work.pop() {
                    if std::mem::replace(&mut seen[b as usize], head) != head {
                        flow.depth[b as usize] = flow.depth[b as usize].saturating_add(1);
                        work.extend_from_slice(flow.preds(b));
                    }
                }
            }
            order = walk(f, |b| if cold(b) { 0 } else { 1 + flow.depth[b as usize].min(100) }, |_, _| {});
        }
        flow.order = order;
        flow
    }
    pub fn preds(&self, b: u32) -> &[u32] {
        &self.pred[self.pred_at[b as usize] as usize..self.pred_at[b as usize + 1] as usize]
    }
    pub fn weight(&self, b: u32) -> f32 {
        [1.0, 10.0, 100.0, 1000.0, 10000.0][self.depth[b as usize].min(4) as usize]
    }
}

/// Which values are live at the end of each block. Only values used outside their own block,
/// or by a phi, take part.
pub struct LiveOut {
    vals: Vec<u32>,
    words: usize,
    bits: Vec<u64>,
}

impl LiveOut {
    /// `uses` holds (block, value) for uses not preceded by the definition in the same block,
    /// `phi_uses` those at the end of a predecessor, and `def_block` each value's block.
    pub fn solve(f: &Function, flow: &Flow, uses: &[(u32, u32)], phi_uses: &[(u32, u32)], def_block: impl Fn(u32) -> u32, index: &mut Vec<u32>) -> LiveOut {
        index.clear();
        index.resize(f.insts.len(), u32::MAX);
        let mut vals = vec![];
        for &(_, v) in uses.iter().chain(phi_uses) {
            if index[v as usize] == u32::MAX {
                index[v as usize] = vals.len() as u32;
                vals.push(v);
            }
        }
        let (nb, words) = (f.blocks.len(), vals.len().div_ceil(64));
        let mut out = vec![0u64; nb * words];
        if words == 0 {
            return LiveOut { vals, words, bits: out };
        }
        let (mut live_in, mut def) = (vec![0u64; nb * words], vec![0u64; nb * words]);
        let set = |bits: &mut [u64], b: u32, g: u32| bits[b as usize * words + g as usize / 64] |= 1 << (g % 64);
        for &(b, v) in uses {
            set(&mut live_in, b, index[v as usize]);
        }
        for &(b, v) in phi_uses {
            set(&mut out, b, index[v as usize]);
        }
        for (g, &v) in vals.iter().enumerate() {
            set(&mut def, def_block(v), g as u32);
        }
        // Starts from the uses, so a block is revisited only when something new is live into it.
        let mut work: Vec<u32> = flow.order.clone();
        let mut queued = vec![true; nb];
        let mut first = vec![true; nb];
        while let Some(b) = work.pop() {
            let at = b as usize * words;
            queued[b as usize] = false;
            for s in successors(f, b) {
                let from = s as usize * words;
                (0..words).for_each(|w| out[at + w] |= live_in[from + w]);
            }
            let mut grew = std::mem::replace(&mut first[b as usize], false);
            for w in at..at + words {
                let new = live_in[w] | out[w] & !def[w];
                grew |= new != live_in[w];
                live_in[w] = new;
            }
            if grew {
                for &p in flow.preds(b) {
                    if !std::mem::replace(&mut queued[p as usize], true) {
                        work.push(p);
                    }
                }
            }
        }
        LiveOut { vals, words, bits: out }
    }
    pub fn at_end(&self, b: u32) -> impl Iterator<Item = u32> + '_ {
        let at = b as usize * self.words;
        self.bits[at..at + self.words].iter().enumerate().flat_map(move |(w, &bits)| {
            let mut m = bits;
            std::iter::from_fn(move || {
                let k = (m != 0).then(|| m.trailing_zeros() as usize)?;
                m &= m - 1;
                Some(self.vals[w * 64 + k])
            })
        })
    }
}
