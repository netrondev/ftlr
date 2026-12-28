use ftl_ir::*;
use std::hash::{BuildHasherDefault, Hasher};

/// The multiply-and-rotate hash that rustc uses for its own tables.
#[derive(Default, Clone, Copy)]
pub struct Fx(u64);
impl Hasher for Fx {
    fn write(&mut self, bytes: &[u8]) {
        bytes.iter().for_each(|&b| self.write_u64(b as u64));
    }
    fn write_u8(&mut self, x: u8) {
        self.write_u64(x as u64);
    }
    fn write_u32(&mut self, x: u32) {
        self.write_u64(x as u64);
    }
    fn write_u64(&mut self, x: u64) {
        self.0 = (self.0.rotate_left(5) ^ x).wrapping_mul(0x517c_c1b7_2722_0a95);
    }
    fn write_usize(&mut self, x: usize) {
        self.write_u64(x as u64);
    }
    fn write_isize(&mut self, x: isize) {
        self.write_u64(x as u64);
    }
    fn finish(&self) -> u64 {
        self.0.rotate_left(20)
    }
}
pub type Map<K, V> = std::collections::HashMap<K, V, BuildHasherDefault<Fx>>;

/// Which value stands in for each removed one.
pub struct Subst(Vec<u32>);
impl Subst {
    pub fn new(n: usize) -> Self {
        Subst((0..n as u32).collect())
    }
    pub fn find(&mut self, v: Value) -> Value {
        let mut k = v.0;
        while let Some(&up) = self.0.get(k as usize)
            && up != k
        {
            let next = self.0.get(up as usize).copied().unwrap_or(up);
            self.0[k as usize] = next;
            k = up;
        }
        Value(k)
    }
    pub fn set(&mut self, v: Value, to: Value) {
        if self.0.len() <= v.idx() {
            self.0.extend(self.0.len() as u32..=v.0);
        }
        self.0[v.idx()] = to.0;
    }
}

pub const fn mask(ty: Ty) -> u64 {
    match ty {
        Ty::I8 => 0xff,
        Ty::I16 => 0xffff,
        Ty::I32 | Ty::F32 => 0xffff_ffff,
        _ => u64::MAX,
    }
}
/// The low bits of `k`, sign-extended.
pub fn signed(ty: Ty, k: u64) -> i64 {
    let up = 64 - ty.bits().min(64);
    (k << up) as i64 >> up
}

/// Drops instructions whose results nothing needs, and renumbers the rest without gaps.
pub fn compact(f: &mut Function) {
    let n = f.insts.len();
    let mut needed = vec![false; n];
    let mut work = vec![];
    for &v in f.blocks.iter().flatten() {
        if f.inst(v).op.has_effect() && !matches!(f.inst(v).op, Op::NonZero(_)) {
            needed[v.idx()] = true;
            work.push(v);
        }
    }
    while let Some(v) = work.pop() {
        f.inst(v).op.for_each_operand(|x| {
            if !std::mem::replace(&mut needed[x.idx()], true) {
                work.push(x);
            }
        });
    }
    for &v in f.blocks.iter().flatten() {
        if let Op::NonZero(p) = f.inst(v).op {
            needed[v.idx()] = needed[p.idx()];
        }
    }
    let mut number = vec![u32::MAX; n];
    let mut count = 0;
    for b in &mut f.blocks {
        b.retain(|v| needed[v.idx()]);
        for v in b {
            number[v.idx()] = count;
            count += 1;
        }
    }
    let mut old = std::mem::take(&mut f.insts);
    f.insts.reserve(count as usize);
    for b in &mut f.blocks {
        for v in b {
            let empty = Inst { op: Op::Undef, ty: None };
            let mut i = std::mem::replace(&mut old[v.idx()], empty);
            i.op.for_each_operand_mut(|x| x.0 = number[x.idx()]);
            *v = Value(f.insts.len() as u32);
            f.insts.push(i);
        }
    }
}
