//! Machine code from IR: instruction selection around the places that `regalloc` chose.
//!
//! rax, rcx, rdx, r11, xmm0, xmm1 and xmm15 are never allocated. An instruction computes in them
//! whenever writing its result early could destroy an operand.

use crate::asm::*;
use crate::plan::{Addr, Base, Plan};
use crate::regalloc::{self, Mask};
use crate::{Code, Target};
use ftl_ir::*;

const INT_ARGS: [Reg; 6] = [RDI, RSI, RDX, RCX, R8, R9];
const PAGE: i32 = 4096;
/// Caller-saved registers first: using them costs nothing when no call is crossed.
const ORDER: [u8; 23] = [6, 7, 8, 9, 10, 3, 14, 15, 12, 13, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30];
const INT_REGS: Mask = 0xf7c8;
const FLOAT_REGS: Mask = 0x7ffc_0000;
const PRESERVED: Mask = 0xf008;
const XTMP: u8 = 15;

enum ArgLoc {
    Int(Reg),
    Float(u8),
    /// Offset in the stack argument area.
    Stack(i32),
}

/// System V argument locations and the size of the stack area.
fn arg_locs(sig: &Sig) -> (Vec<ArgLoc>, i32) {
    let (mut ints, mut floats, mut stack) = (0, 0, 0i32);
    let mut halves_in_regs = false;
    let locs = sig.params.iter().map(|p| match *p {
        Param::Val(t) if t.is_xmm() && floats < 8 => {
            floats += 1;
            ArgLoc::Float(floats - 1)
        }
        Param::Val(t) if !t.is_xmm() && ints < 6 => {
            ints += 1;
            ArgLoc::Int(INT_ARGS[ints - 1])
        }
        Param::Val(Ty::V128) => {
            stack = ((stack + 15) & -16) + 16;
            ArgLoc::Stack(stack - 16)
        }
        Param::Lo128 | Param::Hi128 => {
            if *p == Param::Lo128 {
                halves_in_regs = ints <= 4;
                if !halves_in_regs {
                    stack = (stack + 15) & -16;
                }
            }
            if halves_in_regs {
                ints += 1;
                ArgLoc::Int(INT_ARGS[ints - 1])
            } else {
                stack += 8;
                ArgLoc::Stack(stack - 8)
            }
        }
        Param::Val(_) => {
            stack += 8;
            ArgLoc::Stack(stack - 8)
        }
        Param::ByVal { size, align } => {
            assert!(align <= 16, "by-value argument aligned to {align}");
            let a = align.max(8) as i32;
            let at = (stack + a - 1) & -a;
            stack = at + ((size as i32 + 7) & -8);
            ArgLoc::Stack(at)
        }
    });
    let locs = locs.collect();
    (locs, (stack + 15) & -16)
}

enum RetReg {
    Int(Reg),
    Float(u8),
}

fn ret_regs(rets: &[Ty]) -> Vec<RetReg> {
    let (mut ints, mut floats) = (0, 0);
    rets.iter()
        .map(|t| {
            if t.is_xmm() {
                floats += 1;
                RetReg::Float(floats - 1)
            } else {
                ints += 1;
                RetReg::Int([RAX, RDX][ints - 1])
            }
        })
        .collect()
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Place {
    None,
    R(Reg),
    X(u8),
    /// Offset from rbp.
    S(i32),
    /// The same for 16- and 32-byte values.
    Y(u8),
    W(i32),
}

impl Place {
    fn overlaps(self, o: Place) -> bool {
        match (self, o) {
            (Place::X(a) | Place::Y(a), Place::X(b) | Place::Y(b)) => a == b,
            _ => self == o,
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Src {
    At(Place),
    /// A constant or address: computed after all other moves.
    Make(Value),
    /// Address relative to rbp.
    Lea(i32),
}

struct Move {
    to: Place,
    from: Src,
}

struct Gen<'a> {
    m: &'a Module,
    f: &'a Function,
    plan: &'a Plan<'a>,
    a: Asm,
    place: Vec<Place>,
    /// Offset from rbp of each alloca's memory, or of the pointer to it when over-aligned.
    alloca: Vec<i32>,
    labels: Vec<Label>,
    /// The block emitted after the current one.
    next: Option<Block>,
    saved: Vec<(Reg, i32)>,
    frame: i32,
    /// The end of each call, and its block for panics.
    calls: Vec<(Label, u32)>,
    /// The function has 32-byte values, so all its vector instructions are the AVX ones.
    avx: bool,
    /// The position of the current instruction, as the live ranges count.
    pos: i32,
    /// For values that leave their register: after which position, and where they are then.
    split: Vec<(i32, Place)>,
    /// See `Places`, and the start of each block so far.
    reloads: Vec<(i32, u32)>,
    starts: Vec<i32>,
    /// Constants behind the code, for floats.
    words: Vec<(u64, Label)>,
    rare: Vec<Rare>,
}

/// The part of a conversion for numbers that seldom come, behind the code of the function.
struct Rare {
    what: Conv,
    at: Label,
    done: Label,
    from: u8,
    to: u8,
    /// The type of the float, and whether the integer has 8 bytes.
    float: Ty,
    wide: bool,
}

pub fn compile_function(m: &Module, f: &Function) -> Code {
    let plan = Plan::new(f);
    let params = arg_locs(&f.sig).0;
    let (mut ivs, calls) = plan.intervals(INT_REGS, FLOAT_REGS, |v, hint| match &f.inst(v).op {
        &Op::Param(k) => match params[k as usize] {
            ArgLoc::Int(r) => hint(v, r.0),
            ArgLoc::Float(x) => hint(v, 16 + x),
            ArgLoc::Stack(_) => {}
        },
        Op::Call { sig, args, .. } => {
            for (l, &x) in arg_locs(sig).0.iter().zip(args) {
                let x = plan.canon(x);
                match l {
                    ArgLoc::Int(r) if !plan.free(x) => hint(x, r.0),
                    ArgLoc::Float(n) if !plan.free(x) => hint(x, 16 + n),
                    _ => {}
                }
            }
        }
        _ => {}
    });
    let config = regalloc::Config { order: &ORDER, caller_saved: !PRESERVED, clobbers: &calls };
    let regalloc::Places { loc: locs, slots, used, splits, reloads } = regalloc::allocate(&mut ivs, &config);

    let mut frame = 0i64;
    let mut take = |size: u64, align: u64| {
        frame = (frame + size as i64 + align as i64 - 1) & -(align as i64);
        i32::try_from(-frame).expect("stack frame over 2 GiB")
    };
    let mut saved = vec![];
    for r in 0..16 {
        if (used & PRESERVED) >> r & 1 != 0 {
            saved.push((Reg(r), take(8, 8)));
        }
    }
    let spill: Vec<i32> = (0..slots[0]).map(|_| take(8, 8)).collect();
    let spill_wide: Vec<i32> = (0..slots[1]).map(|_| take(32, 16)).collect();
    let mut avx = false;
    let mut place = vec![Place::None; f.insts.len()];
    let mut alloca = vec![0; f.insts.len()];
    let mut aligned = vec![];
    for &b in &plan.flow.order {
        for &v in &f.blocks[b as usize] {
            let ty = f.inst(v).ty;
            let wide = ty.is_some_and(Ty::is_wide);
            avx |= ty == Some(Ty::V256);
            place[v.idx()] = match locs[v.idx()] {
                regalloc::Loc::Reg(r) if wide => Place::Y(r - 16),
                regalloc::Loc::Slot(s) if wide => Place::W(spill_wide[s as usize]),
                regalloc::Loc::Reg(r) if r < 16 => Place::R(Reg(r)),
                regalloc::Loc::Reg(r) => Place::X(r - 16),
                regalloc::Loc::Slot(s) => Place::S(spill[s as usize]),
                regalloc::Loc::None => match f.inst(v).op {
                    Op::Alloca { size, align } if plan.needs_memory(v) => {
                        alloca[v.idx()] = if align > 16 {
                            let memory = take(size + align as u64, 16);
                            let pointer = take(8, 8);
                            aligned.push((pointer, memory, align as i32));
                            pointer
                        } else {
                            take(size.max(1), align as u64)
                        };
                        Place::None
                    }
                    _ => Place::None,
                },
            };
        }
    }
    let frame = take(0, 16).checked_neg().unwrap();
    let mut a = Asm::default();
    let labels = f.blocks.iter().map(|_| a.label()).collect();
    let mut split = vec![];
    if !splits.is_empty() {
        split = vec![(i32::MAX, Place::None); f.insts.len()];
        for (v, at, slot) in splits {
            let wide = f.ty(Value(v)).is_wide();
            split[v as usize] = (at, if wide { Place::W(spill_wide[slot as usize]) } else { Place::S(spill[slot as usize]) });
        }
    }
    let starts = vec![i32::MAX; if reloads.is_empty() { 0 } else { f.blocks.len() }];
    let mut g = Gen {
        m,
        f,
        plan: &plan,
        a,
        place,
        alloca,
        labels,
        next: None,
        saved,
        frame,
        calls: vec![],
        avx,
        pos: 0,
        split,
        reloads,
        starts,
        words: vec![],
        rare: vec![],
    };
    g.prologue(frame, &aligned, &params);
    let mut at = 0;
    for (k, &b) in plan.flow.order.iter().enumerate() {
        g.next = plan.flow.order.get(k + 1).map(|&b| Block(b));
        g.a.bind(g.labels[b as usize]);
        if let Some(s) = g.starts.get_mut(b as usize) {
            *s = at;
        }
        g.pos = at;
        at += 2;
        for &v in &f.blocks[b as usize] {
            if plan.needed[v.idx()] {
                if plan.takes_position(v) {
                    g.pos = at;
                    at += 2;
                }
                g.inst(Block(b), v);
                // Parameters are there from the start, second results come with the first.
                if !g.split.is_empty() && !matches!(f.inst(v).op, Op::Param(_) | Op::Hi(_)) {
                    g.keep(v);
                }
            }
        }
    }
    g.rare();
    let pads = match f.blocks[0].last().map(|&v| &f.inst(v).op) {
        Some(Op::Pads { pads, .. }) => &pads[..],
        _ => &[],
    };
    let Gen { mut a, saved, calls, labels, words, .. } = g;
    a.words(&words);
    let at = |l: Label| a.at(l);
    let mut parts: Vec<(u32, u32, bool)> = vec![];
    if !pads.is_empty() {
        for &(end, pad) in &calls {
            let (to, catches) = if pad == 0 { (0, false) } else { (at(labels[pads[pad as usize - 1].0.idx()]), pads[pad as usize - 1].1) };
            match parts.last_mut() {
                Some(p) if (p.1, p.2) == (to, catches) => p.0 = at(end),
                _ => parts.push((at(end), to, catches)),
            }
        }
    }
    let mut code = a.finish();
    code.saved = saved.iter().map(|&(r, at)| (r.0, (16 - at) as u32 / 8)).map(|(r, k)| (r, k as u8)).collect();
    code.pads = parts;
    code
}

impl Gen<'_> {
    fn prologue(&mut self, frame: i32, aligned: &[(i32, i32, i32)], params: &[ArgLoc]) {
        self.a.bytes(&[0x55]); // push rbp
        self.a.mov(RBP, RSP);
        // Touch every page, so that an overflow hits the guard page.
        if frame / PAGE > 8 {
            let again = self.a.label();
            self.a.mov_imm(R11, (frame / PAGE) as u64);
            self.a.bind(again);
            self.probe();
            self.a.alu_imm(true, 5, R11, 1);
            self.a.jcc(Cc::Ne, again);
        } else {
            (0..frame / PAGE).for_each(|_| self.probe());
        }
        if frame % PAGE != 0 {
            self.a.alu_imm(true, 5, RSP, frame % PAGE);
        }
        for (r, at) in self.saved.clone() {
            self.a.store64(RBP, at, r);
        }
        for &(pointer, memory, align) in aligned {
            self.a.lea(RAX, Rm::M(RBP, memory + align - 1));
            self.a.alu_imm(true, 4, RAX, -align);
            self.a.store64(RBP, pointer, RAX);
        }
        let mut moves = vec![];
        for &v in &self.f.blocks[0] {
            let Op::Param(k) = self.f.inst(v).op else { continue };
            let to = self.place[v.idx()];
            if to == Place::None {
                continue;
            }
            let from = match (&params[k as usize], self.f.sig.params[k as usize]) {
                (&ArgLoc::Float(x), Param::Val(Ty::V128)) => Src::At(Place::Y(x)),
                // The caller's stack holds at least the return address after it.
                (&ArgLoc::Stack(at), Param::Val(Ty::V128)) => Src::At(Place::W(16 + at)),
                (&ArgLoc::Stack(at), Param::ByVal { .. }) => Src::Lea(16 + at),
                (&ArgLoc::Stack(at), _) => Src::At(Place::S(16 + at)),
                (&ArgLoc::Int(r), _) => Src::At(Place::R(r)),
                (&ArgLoc::Float(x), _) => Src::At(Place::X(x)),
            };
            moves.push(Move { to, from });
        }
        self.shuffle(moves, RAX);
        for &v in self.f.blocks[0].iter().filter(|&&v| matches!(self.f.inst(v).op, Op::Param(_))) {
            self.keep(v);
        }
    }
    fn probe(&mut self) {
        self.a.alu_imm(true, 5, RSP, PAGE);
        self.a.alu_rm_imm(Ty::I64, 1, Rm::M(RSP, 0), 0); // or qword [rsp], 0
    }

    // Reading and writing values. None of the reads changes the flags.

    fn at(&self, v: Value) -> Place {
        let v = self.plan.canon(v).idx();
        match self.split.get(v) {
            Some(s) if self.pos > s.0 => s.1,
            _ => self.place[v],
        }
    }
    /// Stores what an instruction has just put in registers, if they leave them later.
    fn keep(&mut self, v: Value) {
        for v in [Some(v), self.plan.hi_of(v)].into_iter().flatten() {
            if let Some(&(_, to)) = self.split.get(v.idx())
                && to != Place::None
            {
                self.mov(to, self.place[v.idx()]);
            }
        }
    }
    /// Loads or stores 16 bytes, or 32 when `wide`.
    fn load_wide(&mut self, wide: bool, x: u8, m: Rm) {
        if self.avx { self.a.vex(wide, 0, 1, false, 0x10, x, 0, m) } else { self.a.movups_load(x, m) }
    }
    fn store_wide(&mut self, wide: bool, m: Rm, x: u8) {
        if self.avx { self.a.vex(wide, 0, 1, false, 0x11, x, 0, m) } else { self.a.movups_store(m, x) }
    }
    fn get(&mut self, r: Reg, v: Value) {
        match self.f.inst(v).op {
            Op::Const(k) => self.a.mov_imm(r, k),
            Op::Undef => {}
            Op::SymAddr(s) => {
                let local = matches!(self.m.syms[s.idx()].linkage, Linkage::Local | Linkage::Hidden);
                self.a.addr(r, Target::Sym(s), local);
            }
            Op::Alloca { align, .. } => {
                let m = Rm::M(RBP, self.alloca[v.idx()]);
                if align > 16 { self.a.op(None, true, &[0x8b], r.0, m, false) } else { self.a.lea(r, m) }
            }
            _ => self.mov(Place::R(r), self.at(v)),
        }
    }
    /// The register holding `v`, loading it into `tmp` if it is not in one.
    fn reg(&mut self, v: Value, tmp: Reg) -> Reg {
        if !self.plan.free(v)
            && let Place::R(r) = self.at(v)
        {
            return r;
        }
        self.get(tmp, v);
        tmp
    }
    /// The register or stack slot holding `v`, else `tmp`.
    fn rm(&mut self, v: Value, tmp: Reg) -> Rm {
        if !self.plan.free(v)
            && let Place::S(at) = self.at(v)
        {
            return Rm::M(RBP, at);
        }
        Rm::R(self.reg(v, tmp))
    }
    fn getx(&mut self, x: u8, v: Value) {
        if self.f.inst(v).op == Op::Undef {
            return;
        }
        if self.f.ty(v).is_wide() {
            if self.plan.free(v) {
                // pxor x, x
                let m = Rm::R(Reg(x));
                return if self.avx { self.a.vex(true, 0x66, 1, false, 0xef, x, x, m) } else { self.a.sse_op(0x66, 1, false, 0xef, x, m) };
            }
            return self.mov(Place::Y(x), self.at(v));
        }
        match self.word(v) {
            Some(m) => self.a.movq_load(x, m),
            // xorps x, x
            None if self.plan.free(v) => self.a.op(None, false, &[0x0f, 0x57], x, Rm::R(Reg(x)), false),
            None => self.mov(Place::X(x), self.at(v)),
        }
    }
    /// Where a constant that is not 0 is in memory.
    fn word(&mut self, v: Value) -> Option<Rm> {
        let k = self.plan.constant(v).filter(|&k| k != 0 && self.f.ty(v).is_float())?;
        let l = match self.words.iter().rev().take(64).find(|w| w.0 == k) {
            Some(w) => w.1,
            None => {
                self.words.push((k, self.a.label()));
                self.words[self.words.len() - 1].1
            }
        };
        Some(Rm::C(l))
    }
    fn xreg(&mut self, v: Value, tmp: u8) -> u8 {
        if !self.plan.free(v)
            && let Place::X(x) | Place::Y(x) = self.at(v)
        {
            return x;
        }
        self.getx(tmp, v);
        tmp
    }
    fn xrm(&mut self, v: Value, tmp: u8) -> Rm {
        if let Some(m) = self.word(v) {
            return m;
        }
        if !self.plan.free(v)
            && let Place::S(at) = self.at(v)
        {
            return Rm::M(RBP, at);
        }
        // SSE instructions need aligned memory, AVX ones do not.
        if !self.plan.free(v)
            && let Place::W(at) = self.at(v)
            && (self.avx || at & 15 == 0)
        {
            return Rm::M(RBP, at);
        }
        Rm::R(Reg(self.xreg(v, tmp)))
    }
    fn get_ext(&mut self, r: Reg, v: Value, signed: bool) {
        let ty = self.f.ty(v);
        if let Some(k) = self.plan.constant(v) {
            let up = 64 - ty.bits();
            return self.a.mov_imm(r, if signed { ((k << up) as i64 >> up) as u64 } else { k << up >> up });
        }
        let from = self.rm(v, r);
        if ty == Ty::I64 {
            return if from_reg(from) != Some(r) {
                self.a.op(None, true, &[0x8b], r.0, from, false)
            };
        }
        if signed { self.a.sext(ty, r, from) } else { self.a.zext(ty, r, from) }
    }
    fn put(&mut self, v: Value, r: Reg) {
        self.mov(self.at(v), Place::R(r));
    }
    fn putx(&mut self, v: Value, x: u8) {
        let from = if self.f.ty(v).is_wide() { Place::Y(x) } else { Place::X(x) };
        self.mov(self.at(v), from);
    }
    /// Where to compute an integer result: its register, or rax before a `put`.
    fn dst(&self, v: Value) -> Reg {
        if let Place::R(r) = self.at(v) { r } else { RAX }
    }
    fn dstx(&self, v: Value) -> u8 {
        if let Place::X(x) | Place::Y(x) = self.at(v) { x } else { 0 }
    }
    fn is_at(&self, v: Value, p: Place) -> bool {
        !self.plan.free(v) && self.at(v) == p
    }

    fn mov(&mut self, to: Place, from: Place) {
        match (to, from) {
            (Place::None, _) => {}
            (Place::R(a), Place::R(b)) => self.a.mov(a, b),
            (Place::R(a), Place::X(b)) => self.a.movq_from_x(a, b),
            (Place::R(a), Place::S(at)) => self.a.load64(a, RBP, at),
            (Place::X(a), Place::R(b)) => self.a.movq_to_x(a, b),
            (Place::X(a), Place::X(b)) => self.a.movaps(a, b),
            (Place::X(a), Place::S(at)) => self.a.movq_load(a, Rm::M(RBP, at)),
            (Place::S(at), Place::R(b)) => self.a.store64(RBP, at, b),
            (Place::S(at), Place::X(b)) => self.a.movq_store(Rm::M(RBP, at), b),
            (Place::S(a), Place::S(b)) if a == b => {}
            (Place::S(a), Place::S(b)) => {
                self.a.load64(R11, RBP, b);
                self.a.store64(RBP, a, R11);
            }
            (Place::Y(a), Place::Y(b)) if a == b => {}
            (Place::Y(a), Place::Y(b)) if self.avx => self.a.vex(true, 0, 1, false, 0x28, a, 0, Rm::R(Reg(b))),
            (Place::Y(a), Place::Y(b)) => self.a.movaps(a, b),
            (Place::Y(a), Place::W(at)) => self.load_wide(true, a, Rm::M(RBP, at)),
            (Place::W(at), Place::Y(b)) => self.store_wide(true, Rm::M(RBP, at), b),
            (Place::W(a), Place::W(b)) if a == b => {}
            (Place::W(a), Place::W(b)) => {
                self.load_wide(true, 1, Rm::M(RBP, b));
                self.store_wide(true, Rm::M(RBP, a), 1);
            }
            (to, from) => panic!("moving {from:?} to {to:?}"),
        }
    }
    fn is_undef(&self, s: Src) -> bool {
        matches!(s, Src::Make(v) if self.f.inst(v).op == Op::Undef)
    }
    /// Does all moves as if at once. `tmp` must be neither a source nor a destination.
    fn shuffle(&mut self, mut moves: Vec<Move>, tmp: Reg) {
        moves.retain(|m| m.from != Src::At(m.to) && !self.is_undef(m.from));
        let late: Vec<Move> = moves.extract_if(.., |m| !matches!(m.from, Src::At(_))).collect();
        while !moves.is_empty() {
            let ready = (0..moves.len()).find(|&k| moves.iter().enumerate().all(|(j, m)| j == k || !matches!(m.from, Src::At(p) if p.overlaps(moves[k].to))));
            let Some(k) = ready else {
                // Only cycles are left: set one source aside, which frees the move into it.
                let Src::At(from) = moves[0].from else { unreachable!() };
                let aside = match from {
                    Place::X(_) => Place::X(XTMP),
                    Place::Y(_) | Place::W(_) => Place::Y(XTMP),
                    _ => Place::R(tmp),
                };
                self.mov(aside, from);
                moves.iter_mut().filter(|m| m.from == Src::At(from)).for_each(|m| m.from = Src::At(aside));
                continue;
            };
            let Move { to, from: Src::At(from) } = moves.swap_remove(k) else { unreachable!() };
            self.mov(to, from);
        }
        for m in late {
            match (m.from, m.to) {
                (Src::Lea(at), Place::R(r)) => self.a.lea(r, Rm::M(RBP, at)),
                (Src::Lea(at), to) => {
                    self.a.lea(R11, Rm::M(RBP, at));
                    self.mov(to, Place::R(R11));
                }
                (Src::Make(v), Place::X(x) | Place::Y(x)) => self.getx(x, v),
                (Src::Make(v), Place::W(_)) => {
                    self.getx(XTMP, v);
                    self.mov(m.to, Place::Y(XTMP));
                }
                (Src::Make(v), Place::R(r)) => self.get(r, v),
                (Src::Make(v), to) => {
                    if let (Place::S(at), Some(k)) = (to, self.plan.imm(v)) {
                        self.a.store_imm(Ty::I64, Rm::M(RBP, at), k);
                        continue;
                    }
                    self.get(R11, v);
                    self.mov(to, Place::R(R11));
                }
                (Src::At(_), _) => unreachable!(),
            }
        }
    }
    fn source(&self, v: Value) -> Src {
        if self.plan.free(v) { Src::Make(v) } else { Src::At(self.at(v)) }
    }
    /// An address as an operand; may load its parts into `base` and `index`.
    fn mem(&mut self, a: Addr, base: Reg, index: Reg) -> Rm {
        let (b, disp) = match a.base {
            Base::Val(v) => (self.reg(v, base), a.disp),
            Base::Frame(v) => (RBP, a.disp + self.alloca[v.idx()]),
        };
        match a.index {
            Some((i, scale)) => Rm::X(b, self.reg(i, index), scale, disp),
            None => Rm::M(b, disp),
        }
    }

    // Control flow.

    /// The moves that give the phis of `to` their values for the edge from `from`.
    fn edge(&self, from: Block, to: Block) -> Vec<Move> {
        let mut moves = vec![];
        for &p in &self.f.blocks[to.idx()] {
            let Op::Phi(inputs) = &self.f.inst(p).op else { break };
            let to = self.place[p.idx()];
            if to != Place::None {
                let x = inputs.iter().find(|x| x.0 == from).expect("phi input").1;
                moves.push(Move { to, from: self.source(x) });
            }
        }
        if let Some(&start) = self.starts.get(to.idx()).filter(|&&s| s < self.pos) {
            let first = self.reloads.partition_point(|r| r.0 < start);
            for v in self.reloads[first..].iter().take_while(|r| r.0 == start).map(|r| r.1 as usize) {
                let (end, slot) = self.split[v];
                if self.pos > end {
                    moves.push(Move { to: self.place[v], from: Src::At(slot) });
                }
            }
        }
        moves.retain(|m| m.from != Src::At(m.to) && !self.is_undef(m.from));
        moves
    }
    fn goto(&mut self, from: Block, to: Block) {
        let moves = self.edge(from, to);
        self.take_edge(moves, to);
    }
    fn take_edge(&mut self, moves: Vec<Move>, to: Block) {
        self.shuffle(moves, RAX);
        if self.next != Some(to) {
            self.a.jmp(self.labels[to.idx()]);
        }
    }
    fn branch(&mut self, b: Block, mut c: Cc, t: Block, f: Block) {
        let (mut t, mut f) = ((self.edge(b, t), t), (self.edge(b, f), f));
        // Jump on the condition straight to a block that needs no moves, best the farther one.
        if !t.0.is_empty() || (f.0.is_empty() && self.next == Some(t.1)) {
            std::mem::swap(&mut t, &mut f);
            c = c.not();
        }
        if t.0.is_empty() {
            self.a.jcc(c, self.labels[t.1.idx()]);
            return self.take_edge(f.0, f.1);
        }
        let other = self.a.label();
        self.a.jcc(c, other);
        self.shuffle(f.0, RAX);
        self.a.jmp(self.labels[f.1.idx()]);
        self.a.bind(other);
        self.take_edge(t.0, t.1);
    }

    /// A branch on several comparisons, that all have to hold or one of them: a jump for each is
    /// shorter than to make one bit of them, and mostly the first one decides.
    fn branch_tests(&mut self, b: Block, user: Value, all: bool, tests: &[Value], t: Block, f: Block) {
        // Where the first that decides goes.
        let early = if all { f } else { t };
        let (last, others) = tests.split_last().unwrap();
        let moves = self.edge(b, early);
        let stub = if moves.is_empty() { self.labels[early.idx()] } else { self.a.label() };
        for &x in others {
            let c = self.flags(user, x);
            self.a.jcc(if all { c.not() } else { c }, stub);
        }
        let c = self.flags(user, *last);
        if moves.is_empty() {
            return self.branch(b, c, t, f);
        }
        self.a.jcc(if all { c.not() } else { c }, stub);
        let late = if all { t } else { f };
        let onward = self.edge(b, late);
        self.shuffle(onward, RAX);
        self.a.jmp(self.labels[late.idx()]);
        self.a.bind(stub);
        self.take_edge(moves, early);
    }

    /// Computes the condition of `user` into the flags.
    fn flags(&mut self, user: Value, cond: Value) -> Cc {
        if self.plan.fused(user, cond) {
            match self.f.inst(cond).op {
                Op::Cmp(op, x, y) => return self.compare(op, x, y),
                Op::Ovf(op, x, y) => return self.ovf(op, x, y),
                _ => unreachable!(),
            }
        }
        match self.rm(cond, RAX) {
            Rm::R(r) => self.a.test8(r),
            m => self.a.alu_rm_imm(Ty::I8, 7, m, 0),
        }
        Cc::Ne
    }

    fn inst(&mut self, b: Block, v: Value) {
        let f = self.f;
        let i = f.inst(v);
        match &i.op {
            Op::Const(_) | Op::Undef | Op::SymAddr(_) | Op::Alloca { .. } | Op::Param(_) | Op::Phi(_) | Op::Hi(_) => {}
            &Op::Load(p) | &Op::AtomicLoad(p) => {
                let m = self.mem(self.plan.addr(v, p, true), RCX, RDX);
                let (ty, d) = (i.ty.unwrap(), self.dst(v));
                match ty {
                    Ty::V128 | Ty::V256 => {
                        let x = self.dstx(v);
                        self.load_wide(ty == Ty::V256, x, m);
                        self.putx(v, x);
                    }
                    Ty::F32 | Ty::F64 => {
                        let x = self.dstx(v);
                        self.a.sse(ty, 0x10, x, m);
                        self.putx(v, x);
                    }
                    _ => {
                        self.a.zext(ty, d, m);
                        self.put(v, d);
                    }
                }
            }
            &Op::Store { ptr, val } | &Op::AtomicStore { ptr, val, fence: false } => {
                let ty = f.ty(val);
                let m = self.mem(self.plan.addr(v, ptr, true), RCX, RDX);
                if ty.is_wide() {
                    let x = self.xreg(val, 0);
                    self.store_wide(ty == Ty::V256, m, x);
                } else if let Some(k) = self.plan.imm(val) {
                    self.a.store_imm(ty, m, k);
                } else if ty.is_float()
                    && let Place::X(x) = self.at(val)
                {
                    self.a.sse(ty, 0x11, x, m);
                } else {
                    let r = self.reg(val, RAX);
                    let ty = match ty {
                        Ty::F32 => Ty::I32,
                        Ty::F64 => Ty::I64,
                        t => t,
                    };
                    self.a.sized(ty, 0x89, r.0, m);
                }
            }
            &Op::Bin(op, x, y) => self.bin(v, op, x, y),
            &Op::Un(op, x) => self.un(v, op, x),
            &Op::Vec { code, a, b } => self.vec(v, code, a, b),
            &Op::Cmp(op, x, y) => self.cmp(v, op, x, y),
            &Op::Conv(op, x) => self.conv(v, op, x),
            &Op::Ovf(op, x, y) => {
                let c = self.ovf(op, x, y);
                self.set(v, c);
            }
            &Op::Select { cond, t, f } => {
                let c = self.flags(v, cond);
                // Straight into the register of the result, if that is not needed before.
                if let Place::R(d) = self.at(v) {
                    let is = |x: Value| !self.plan.free(x) && self.at(x) == Place::R(d);
                    let (c, first, other) = if is(t) { (c.not(), t, f) } else { (c, f, t) };
                    if !is(other) && !matches!(self.at(other), Place::X(_)) {
                        self.get(d, first);
                        let m = self.rm(other, RCX);
                        self.a.cmov(c, d, m);
                        return;
                    }
                }
                self.get(RAX, f);
                let t = if let Place::X(_) = self.at(t) {
                    self.get(RCX, t);
                    Rm::R(RCX)
                } else {
                    self.rm(t, RCX)
                };
                self.a.cmov(c, RAX, t);
                self.put(v, RAX);
            }
            Op::Call { callee, sig, args, pad } => self.call(v, *callee, sig, args, *pad),
            &Op::Mark { ptr, on } => {
                let to = self.mem(self.plan.addr(v, ptr, true), RCX, RDX);
                self.a.op(None, false, &[0xc6], 0, to, false);
                self.a.bytes(&[on as u8]);
            }
            Op::NonZero(_) | Op::Gone(_) => {}
            Op::Caught => {
                // Arguments of the call may still be there.
                self.a.lea(RSP, Rm::M(RBP, -self.frame));
                self.put(v, RAX);
            }
            &Op::Resume(x) => {
                self.get(INT_ARGS[0], x);
                self.a.call(Target::Lib("_Unwind_Resume"));
                self.a.bytes(&[0x0f, 0x0b]);
                let end = self.a.label();
                self.a.bind(end);
                self.calls.push((end, 0));
            }
            &Op::Pads { body, .. } => self.goto(b, body),
            &Op::MemCopy { dst, src, len } if self.plan.short(len).is_some() => {
                let to = self.mem(self.plan.addr(v, dst, false), RCX, RCX);
                let from = self.mem(self.plan.addr(v, src, false), RDX, RDX);
                self.copy(to, from, self.plan.short(len).unwrap());
            }
            &Op::MemCopy { dst, src, len } => self.lib("memcpy", [dst, src, len]),
            &Op::MemMove { dst, src, len } => self.lib("memmove", [dst, src, len]),
            &Op::MemSet { dst, byte, len } => self.lib("memset", [dst, byte, len]),
            &Op::AtomicStore { ptr, val, fence: true } => {
                self.get(RCX, ptr);
                self.get(RAX, val);
                self.a.sized(f.ty(val), 0x87, 0, Rm::M(RCX, 0)); // xchg locks by itself
            }
            &Op::AtomicRmw { op, ptr, val } => self.rmw(v, op, ptr, val),
            &Op::CmpXchg { ptr, expected, new } => {
                self.get(RCX, ptr);
                self.get(RAX, expected);
                self.get(RDX, new);
                self.a.locked(f.ty(new), 0xb1, RDX, RCX);
                self.a.setcc(Cc::E, RDX);
                self.put(v, RAX);
                if let Some(h) = self.plan.hi_of(v) {
                    self.put(h, RDX);
                }
            }
            Op::Fence => self.a.bytes(&[0x0f, 0xae, 0xf0]), // mfence
            &Op::Br(to) => self.goto(b, to),
            &Op::CondBr { cond, t, f } => {
                if let Some((all, tests)) = self.plan.tests(v, cond) {
                    return self.branch_tests(b, v, all, &tests, t, f);
                }
                let c = self.flags(v, cond);
                self.branch(b, c, t, f);
            }
            Op::Switch { on, cases, default } => {
                self.get_ext(RDX, *on, false);
                let ty = f.ty(*on);
                for &(k, to) in cases {
                    let k = if ty.bits() == 64 { k } else { k & ((1 << ty.bits()) - 1) };
                    match i32::try_from(k as i64) {
                        Ok(k) => self.a.alu_imm(true, 7, RDX, k),
                        Err(_) => {
                            self.a.mov_imm(RCX, k);
                            self.a.sized(Ty::I64, 0x39, RCX.0, Rm::R(RDX));
                        }
                    }
                    let moves = self.edge(b, to);
                    if moves.is_empty() {
                        self.a.jcc(Cc::E, self.labels[to.idx()]);
                        continue;
                    }
                    let no = self.a.label();
                    self.a.jcc(Cc::Ne, no);
                    self.shuffle(moves, RAX);
                    self.a.jmp(self.labels[to.idx()]);
                    self.a.bind(no);
                }
                self.goto(b, *default);
            }
            Op::Ret(vals) => {
                let regs = ret_regs(&f.sig.rets);
                // Floats first: making a constant one goes through rax.
                for (r, &x) in regs.iter().zip(vals) {
                    if let RetReg::Float(n) = r {
                        self.getx(*n, x);
                    }
                }
                for (r, &x) in regs.iter().zip(vals) {
                    if let RetReg::Int(r) = r {
                        self.get(*r, x);
                    }
                }
                for (r, at) in self.saved.clone() {
                    self.a.load64(r, RBP, at);
                }
                self.leave_avx();
                self.a.bytes(&[0xc9, 0xc3]); // leave; ret
            }
            &Op::TlsAddr(s) => {
                self.leave_avx();
                self.a.tls_addr(Target::Sym(s));
                self.put(v, RAX);
            }
            Op::Raw { code, ins, outs } => {
                let moves = ins.iter().map(|&(r, x)| Move { to: Place::R(Reg(r)), from: self.source(x) }).collect();
                self.shuffle(moves, R11);
                self.a.bytes(code);
                // Its registers are gone.
                self.pos += 1;
                for &(r, p) in outs {
                    self.get(R11, p);
                    self.a.store64(R11, 0, Reg(r));
                }
            }
            Op::Suspend { .. } => unreachable!("split before"),
            Op::Trap | Op::Unreachable => self.a.bytes(&[0x0f, 0x0b]), // ud2
        }
    }

    /// vzeroupper: SSE code runs slowly while the upper halves are in use.
    fn leave_avx(&mut self) {
        if self.avx {
            self.a.bytes(&[0xc5, 0xf8, 0x77]);
        }
    }

    fn vec(&mut self, v: Value, code: VecOp, a: Value, b: Option<Value>) {
        let VecOp { prefix, map, op, imm, ext } = code;
        let ty = self.f.ty(v);
        let wide = ty == Ty::V256 || self.f.ty(a) == Ty::V256;
        if code == VecOp::MOVD {
            let r = self.reg(a, RAX);
            let (x, w) = (self.dstx(v), self.f.ty(a) == Ty::I64);
            if self.avx {
                self.a.vex(false, prefix, map, w, op, x, 0, Rm::R(r));
            } else {
                self.a.sse_op(prefix, map, w, op, x, Rm::R(r));
            }
            return self.putx(v, x);
        }
        if !ty.is_wide() {
            let (d, x) = (self.dst(v), self.xreg(a, 0));
            if self.avx {
                self.a.vex(wide, prefix, map, false, op, d.0, 0, Rm::R(Reg(x)));
            } else {
                self.a.sse_op(prefix, map, false, op, d.0, Rm::R(Reg(x)));
            }
            return self.put(v, d);
        }
        // With an operand in memory, these do something else.
        let other = matches!((map, op), (1, 0x12 | 0x16) | (3, 0x21));
        let operand = |s: &mut Self, b: Value| if other { Rm::R(Reg(s.xreg(b, 1))) } else { s.xrm(b, 1) };
        let mut d = self.dstx(v);
        if self.avx {
            // Map 3 instructions on quadwords (vpermq) set W; the others ignore it.
            let w = map == 3 && op == 0;
            match (b, ext) {
                (Some(b), _) => {
                    let (y, x) = (operand(self, b), self.xreg(a, 0));
                    self.a.vex(wide, prefix, map, w, op, d, x, y);
                }
                (None, Some(ext)) => {
                    let x = self.xreg(a, 0);
                    self.a.vex(wide, prefix, map, w, op, ext, d, Rm::R(Reg(x)));
                }
                // The source of an extension or broadcast may be shorter than its register.
                (None, None) => {
                    let x = self.xreg(a, 0);
                    self.a.vex(wide, prefix, map, w, op, d, 0, Rm::R(Reg(x)));
                }
            }
        } else {
            match (b, ext) {
                (Some(b), _) => {
                    let y = operand(self, b);
                    if y == Rm::R(Reg(d)) && !self.is_at(a, Place::Y(d)) {
                        d = 0;
                    }
                    self.getx(d, a);
                    self.a.sse_op(prefix, map, false, op, d, y);
                }
                (None, Some(ext)) => {
                    self.getx(d, a);
                    self.a.sse_op(prefix, map, false, op, ext, Rm::R(Reg(d)));
                }
                (None, None) => {
                    let x = self.xreg(a, 0);
                    self.a.sse_op(prefix, map, false, op, d, Rm::R(Reg(x)));
                }
            }
        }
        if let Some(k) = imm {
            self.a.bytes(&[k]);
        }
        self.putx(v, d);
    }

    /// Copies `n` bytes through rax and xmm0.
    fn copy(&mut self, to: Rm, from: Rm, n: i32) {
        let offset = |m: Rm, at: i32| match m {
            Rm::M(b, d) => Rm::M(b, d + at),
            Rm::X(b, i, s, d) => Rm::X(b, i, s, d + at),
            Rm::R(_) | Rm::C(_) => unreachable!(),
        };
        let mut at = 0;
        while at < n {
            let size = [16, 8, 4, 2, 1].into_iter().find(|&s| s <= n - at).unwrap();
            let (from, to) = (offset(from, at), offset(to, at));
            if size == 16 {
                self.load_wide(false, 0, from);
                self.store_wide(false, to, 0);
            } else {
                let ty = [Ty::I8, Ty::I16, Ty::I32, Ty::I64][size.trailing_zeros() as usize];
                self.a.zext(ty, RAX, from);
                self.a.sized(ty, 0x89, 0, to);
            }
            at += size;
        }
    }
    fn lib(&mut self, name: &'static str, args: [Value; 3]) {
        let moves = INT_ARGS.into_iter().zip(args).map(|(r, x)| Move { to: Place::R(r), from: self.source(x) }).collect();
        self.shuffle(moves, RAX);
        if name == "memset" {
            self.a.zext(Ty::I8, RSI, Rm::R(RSI));
        }
        self.leave_avx();
        self.a.call(Target::Lib(name));
    }

    fn bin(&mut self, v: Value, op: Bin, mut x: Value, mut y: Value) {
        let ty = self.f.ty(x);
        let w = ty.size() == 8;
        if ty.is_float() {
            let o = match op {
                Bin::FAdd => 0x58,
                Bin::FMul => 0x59,
                Bin::FSub => 0x5c,
                _ => 0x5e,
            };
            if let Some((p, x)) = self.plan.folded(v) {
                let d = self.dstx(v);
                let m = self.mem(self.plan.addr(v, p, true), RCX, RDX);
                self.getx(d, x);
                self.a.sse(ty, o, d, m);
                return self.putx(v, d);
            }
            // A constant is best the one from memory.
            if self.plan.constant(x).is_some() && matches!(op, Bin::FAdd | Bin::FMul) {
                std::mem::swap(&mut x, &mut y);
            }
            let mut d = self.dstx(v);
            if self.is_at(y, Place::X(d)) && !self.is_at(x, Place::X(d)) {
                if matches!(op, Bin::FAdd | Bin::FMul) { std::mem::swap(&mut x, &mut y) } else { d = 0 }
            }
            let from = self.xrm(y, 1);
            self.getx(d, x);
            self.a.sse(ty, o, d, from);
            return self.putx(v, d);
        }
        let mut d = self.dst(v);
        match op {
            Bin::UMulHi => {
                self.get_ext(RAX, x, false);
                self.get_ext(RCX, y, false);
                self.a.op(None, true, &[0xf7], 4, Rm::R(RCX), false);
                return self.put(v, RDX);
            }
            Bin::SDiv | Bin::SRem | Bin::UDiv | Bin::URem => {
                let signed = matches!(op, Bin::SDiv | Bin::SRem);
                self.get_ext(RCX, y, signed);
                self.get_ext(RAX, x, signed);
                if signed {
                    if w {
                        self.a.bytes(&[0x48]);
                    }
                    self.a.bytes(&[0x99]); // cdq, cqo
                } else {
                    self.a.op(None, false, &[0x31], 2, Rm::R(RDX), false);
                }
                self.a.op(None, w, &[0xf7], if signed { 7 } else { 6 }, Rm::R(RCX), false);
                let rem = matches!(op, Bin::SRem | Bin::URem);
                return self.put(v, if rem { RDX } else { RAX });
            }
            Bin::Shl | Bin::Shr | Bin::Sar | Bin::Rotl | Bin::Rotr => {
                let ext = match op {
                    Bin::Rotl => 0,
                    Bin::Rotr => 1,
                    Bin::Shl => 4,
                    Bin::Shr => 5,
                    _ => 7,
                };
                let count = self.plan.constant(y).map(|k| k as u32 & (ty.bits() - 1).max(31));
                if count.is_none() {
                    self.get(RCX, y);
                }
                match op {
                    Bin::Shr | Bin::Sar => self.get_ext(d, x, op == Bin::Sar),
                    _ => self.get(d, x),
                }
                // Rotation needs the exact width; shifts work on the extended operand.
                let t = if ext < 2 || w { ty } else { Ty::I32 };
                match count {
                    Some(k) => {
                        self.a.sized(t, 0xc1, ext, Rm::R(d));
                        self.a.bytes(&[k as u8]);
                    }
                    None => self.a.sized(t, 0xd3, ext, Rm::R(d)),
                }
                return self.put(v, d);
            }
            _ => {}
        }
        if op != Bin::Sub && self.plan.constant(x).is_some() {
            std::mem::swap(&mut x, &mut y);
        }
        let imm = self.plan.imm(y);
        if op == Bin::Mul
            && let Some(k) = imm
        {
            let from = self.rm(x, d);
            self.a.imul_imm(w, d, from, k);
            return self.put(v, d);
        }
        // Addition into a third register.
        if op == Bin::Add
            && !self.plan.free(x)
            && let Place::R(a) = self.at(x)
            && a != d
        {
            if let Some(k) = imm {
                self.a.lea(d, Rm::M(a, k));
                return self.put(v, d);
            }
            if !self.plan.free(y)
                && let Place::R(b) = self.at(y)
                && b != d
            {
                self.a.lea(d, Rm::X(a, b, 0, 0));
                return self.put(v, d);
            }
        }
        if self.is_at(y, Place::R(d)) && !self.is_at(x, Place::R(d)) {
            if op == Bin::Sub { d = RAX } else { std::mem::swap(&mut x, &mut y) }
        }
        let (o, ext) = match op {
            Bin::Add => (0x03, 0),
            Bin::Or => (0x0b, 1),
            Bin::And => (0x23, 4),
            Bin::Sub => (0x2b, 5),
            Bin::Xor => (0x33, 6),
            _ => (0xaf, 0),
        };
        if let Some(k) = imm {
            self.get(d, x);
            self.a.alu_imm(w, ext, d, k);
        } else {
            let from = self.rm(y, RCX);
            self.get(d, x);
            if op == Bin::Mul {
                self.a.op(None, w, &[0x0f, 0xaf], d.0, from, false);
            } else {
                self.a.op(None, w, &[o], d.0, from, false);
            }
        }
        self.put(v, d);
    }

    fn un(&mut self, v: Value, op: Un, x: Value) {
        let ty = self.f.ty(x);
        let (w, bits) = (ty.size() == 8, ty.bits());
        let rax = Rm::R(RAX);
        match op {
            Un::FSqrt => {
                self.getx(0, x);
                self.a.sse(ty, 0x51, 0, Rm::R(Reg(0)));
                return self.putx(v, 0);
            }
            Un::FNeg | Un::FAbs => {
                self.get(RAX, x);
                let sign = 1u64 << (bits - 1);
                self.a.mov_imm(RCX, if op == Un::FNeg { sign } else { sign - 1 });
                self.a.op(None, true, &[if op == Un::FNeg { 0x31 } else { 0x21 }], 1, rax, false);
            }
            Un::Neg | Un::Not => {
                self.get(RAX, x);
                self.a.op(None, w, &[0xf7], if op == Un::Neg { 3 } else { 2 }, rax, false);
            }
            Un::Bswap => {
                self.get(RAX, x);
                match bits {
                    8 => {}
                    16 => self.a.bytes(&[0x66, 0xc1, 0xc0, 8]), // rol ax, 8
                    32 => self.a.bytes(&[0x0f, 0xc8]),
                    _ => self.a.bytes(&[0x48, 0x0f, 0xc8]),
                }
            }
            Un::Clz | Un::Ctz => {
                // bsr and bsf leave the zero flag set for zero input; (2w-1)^(w-1) == w.
                self.get_ext(RAX, x, false);
                let clz = op == Un::Clz;
                self.a.mov_imm(RCX, if clz { 2 * bits - 1 } else { bits } as u64);
                self.a.op(None, true, &[0x0f, if clz { 0xbd } else { 0xbc }], 0, rax, false);
                self.a.cmov(Cc::E, RAX, Rm::R(RCX));
                if clz {
                    self.a.alu_imm(false, 6, RAX, bits as i32 - 1);
                }
            }
            Un::Popcnt => {
                // The popcnt instruction is not in the x86-64 baseline.
                self.get_ext(RAX, x, false);
                let and = |s: &mut Self, r: Reg, k: u64| {
                    s.a.mov_imm(RDX, k);
                    s.a.op(None, true, &[0x21], 2, Rm::R(r), false);
                };
                self.a.mov(RCX, RAX);
                self.a.shift_imm(true, 5, RCX, 1);
                and(self, RCX, 0x5555_5555_5555_5555);
                self.a.op(None, true, &[0x29], 1, rax, false);
                self.a.mov(RCX, RAX);
                self.a.shift_imm(true, 5, RCX, 2);
                and(self, RCX, 0x3333_3333_3333_3333);
                and(self, RAX, 0x3333_3333_3333_3333);
                self.a.op(None, true, &[0x01], 1, rax, false);
                self.a.mov(RCX, RAX);
                self.a.shift_imm(true, 5, RCX, 4);
                self.a.op(None, true, &[0x01], 1, rax, false);
                and(self, RAX, 0x0f0f_0f0f_0f0f_0f0f);
                self.a.mov_imm(RCX, 0x0101_0101_0101_0101);
                self.a.op(None, true, &[0x0f, 0xaf], 0, Rm::R(RCX), false);
                self.a.shift_imm(true, 5, RAX, 56);
            }
        }
        self.put(v, RAX);
    }

    /// Stores a condition as 0 or 1.
    fn set(&mut self, v: Value, c: Cc) {
        let d = self.dst(v);
        self.a.setcc(c, d);
        self.put(v, d);
    }

    /// Sets the flags for a comparison; not for `FEq` and `FNe`, which need two of them.
    fn compare(&mut self, op: Cmp, mut x: Value, mut y: Value) -> Cc {
        let ty = self.f.ty(x);
        if op.is_float() {
            // `a < b` is tested as `b > a`: only "above" is false for unordered operands.
            if matches!(op, Cmp::FLt | Cmp::FLe) {
                std::mem::swap(&mut x, &mut y);
            }
            let b = self.xrm(y, 1);
            let a = self.xreg(x, 0);
            self.a.ucomis(ty, a, b);
            return if matches!(op, Cmp::FLt | Cmp::FGt) { Cc::A } else { Cc::Ae };
        }
        let mut c = match op {
            Cmp::Eq => Cc::E,
            Cmp::Ne => Cc::Ne,
            Cmp::Slt => Cc::L,
            Cmp::Sle => Cc::Le,
            Cmp::Sgt => Cc::G,
            Cmp::Sge => Cc::Ge,
            Cmp::Ult => Cc::B,
            Cmp::Ule => Cc::Be,
            Cmp::Ugt => Cc::A,
            _ => Cc::Ae,
        };
        if self.plan.constant(x).is_some() {
            std::mem::swap(&mut x, &mut y);
            c = c.swapped();
        }
        let a = self.rm(x, RAX);
        match (self.plan.imm(y), a) {
            (Some(0), Rm::R(r)) => self.a.sized(ty, 0x85, r.0, a),
            // A 16-bit immediate behind a size prefix stalls the decoder.
            (Some(k), _) if ty != Ty::I16 || i8::try_from(k).is_ok() => self.a.alu_rm_imm(ty, 7, a, k),
            (None, Rm::R(r))
                if !self.plan.free(y)
                    && let Place::S(at) = self.at(y) =>
            {
                self.a.sized(ty, 0x3b, r.0, Rm::M(RBP, at))
            }
            _ => {
                let b = self.reg(y, RCX);
                self.a.sized(ty, 0x39, b.0, a);
            }
        }
        c
    }
    fn cmp(&mut self, v: Value, op: Cmp, x: Value, y: Value) {
        if let Cmp::FEq | Cmp::FNe = op {
            let (b, a) = (self.xrm(y, 1), self.xreg(x, 0));
            self.a.ucomis(self.f.ty(x), a, b);
            let eq = op == Cmp::FEq;
            self.a.setcc(if eq { Cc::Np } else { Cc::P }, RCX);
            self.a.setcc(if eq { Cc::E } else { Cc::Ne }, RAX);
            self.a.op(None, false, &[if eq { 0x21 } else { 0x09 }], 1, Rm::R(RAX), false);
            return self.put(v, RAX);
        }
        let c = self.compare(op, x, y);
        self.set(v, c);
    }

    fn rare(&mut self) {
        for Rare { what, at, done, from, to, float, wide } in std::mem::take(&mut self.rare) {
            let a = &mut self.a;
            a.bind(at);
            let clear = |a: &mut Asm, r: Reg| a.op(None, false, &[0x31], r.0, Rm::R(r), false);
            match what {
                // With the top bit set: halve, keeping the lost bit sticky, and double.
                Conv::UIToF => {
                    a.mov(RCX, RAX);
                    a.shift_imm(true, 5, RAX, 1);
                    a.alu_imm(false, 4, RCX, 1);
                    a.op(None, true, &[0x09], 1, Rm::R(RAX), false);
                    a.int_to_float(float, true, to, RAX);
                    a.sse(float, 0x58, to, Rm::R(Reg(to)));
                }
                // Here is the smallest number: right for what is too small, and one more than the largest.
                Conv::FToSI => {
                    let nan = a.label();
                    a.op(None, false, &[0x0f, 0x57], 1, Rm::R(Reg(1)), false);
                    a.ucomis(float, from, Rm::R(Reg(1)));
                    a.jcc(Cc::P, nan);
                    a.jcc(Cc::B, done);
                    a.alu_imm(wide, 5, Reg(to), 1);
                    a.jmp(done);
                    a.bind(nan);
                    clear(a, Reg(to));
                }
                // From 2^63 up: subtract it, convert, and put the top bit back.
                _ => {
                    let (zero, max) = (a.label(), a.label());
                    a.mov_imm(RCX, if float == Ty::F64 { 2f64.powi(63).to_bits() } else { 2f32.powi(63).to_bits() as u64 });
                    a.movq_to_x(1, RCX);
                    a.ucomis(float, from, Rm::R(Reg(1)));
                    a.jcc(Cc::B, zero);
                    a.movaps(0, from);
                    a.sse(float, 0x5c, 0, Rm::R(Reg(1)));
                    a.float_to_int(float, true, Reg(to), 0);
                    a.op(None, true, &[0x85], to, Rm::R(Reg(to)), false);
                    a.jcc(Cc::S, max);
                    a.mov_imm(RCX, 1 << 63);
                    a.op(None, true, &[0x09], RCX.0, Rm::R(Reg(to)), false);
                    a.jmp(done);
                    a.bind(max);
                    a.alu_imm(true, 1, Reg(to), -1);
                    a.jmp(done);
                    a.bind(zero);
                    clear(a, Reg(to));
                }
            }
            a.jmp(done);
        }
    }

    fn conv(&mut self, v: Value, op: Conv, x: Value) {
        let (from, to) = (self.f.ty(x), self.f.ty(v));
        match op {
            Conv::SExt | Conv::ZExt => {
                let d = self.dst(v);
                self.get_ext(d, x, op == Conv::SExt);
                self.put(v, d)
            }
            Conv::Trunc | Conv::Bitcast => {
                if let Place::X(d) = self.at(v) {
                    self.getx(d, x);
                } else {
                    let r = self.reg(x, RAX);
                    self.put(v, r);
                }
            }
            Conv::SIToF => {
                let d = self.dstx(v);
                let r = if from.size() >= 4 && self.plan.constant(x).is_none() {
                    self.reg(x, RAX)
                } else {
                    self.get_ext(RAX, x, true);
                    RAX
                };
                self.a.int_to_float(to, from.size() != 4, d, r);
                self.putx(v, d)
            }
            Conv::UIToF => {
                let d = self.dstx(v);
                self.get_ext(RAX, x, false);
                if from.size() == 8 {
                    let (big, done) = (self.a.label(), self.a.label());
                    self.a.op(None, true, &[0x85], 0, Rm::R(RAX), false);
                    self.a.jcc(Cc::S, big);
                    self.a.int_to_float(to, true, d, RAX);
                    self.a.bind(done);
                    self.rare.push(Rare { what: op, at: big, done, from: RAX.0, to: d, float: to, wide: true });
                } else {
                    self.a.int_to_float(to, true, d, RAX);
                }
                self.putx(v, d)
            }
            Conv::FToSI | Conv::FToUI => {
                // Whatever does not fit gives the smallest number.
                let (x, d, w) = (self.xreg(x, 0), self.dst(v), to == Ty::I64);
                let (at, done) = (self.a.label(), self.a.label());
                self.a.float_to_int(from, w, d, x);
                if op == Conv::FToSI {
                    self.a.alu_imm(w, 7, d, 1);
                    self.a.jcc(Cc::O, at);
                } else {
                    self.a.op(None, true, &[0x85], d.0, Rm::R(d), false);
                    self.a.jcc(Cc::S, at);
                }
                self.a.bind(done);
                self.rare.push(Rare { what: op, at, done, from: x, to: d.0, float: from, wide: w });
                self.put(v, d)
            }
            Conv::FExt | Conv::FTrunc => {
                self.getx(0, x);
                self.a.sse(from, 0x5a, 0, Rm::R(Reg(0)));
                self.putx(v, 0)
            }
        }
    }

    /// Sets the flags so that the returned condition tells whether the operation overflows.
    fn ovf(&mut self, op: Ovf, x: Value, y: Value) -> Cc {
        let ty = self.f.ty(x);
        self.get(RAX, x);
        let c = match op {
            Ovf::SAdd | Ovf::SSub | Ovf::SMul | Ovf::UMul => Cc::O,
            _ => Cc::B,
        };
        match op {
            // One-operand imul and mul set the flag when the high half matters.
            Ovf::SMul | Ovf::UMul => {
                let y = self.rm(y, RCX);
                self.a.sized(ty, 0xf7, if op == Ovf::SMul { 5 } else { 4 }, y);
            }
            _ => {
                let add = matches!(op, Ovf::SAdd | Ovf::UAdd);
                match self.plan.imm(y) {
                    Some(k) => self.a.alu_rm_imm(ty, if add { 0 } else { 5 }, Rm::R(RAX), k),
                    None => {
                        let y = self.rm(y, RCX);
                        self.a.sized(ty, if add { 0x03 } else { 0x2b }, RAX.0, y);
                    }
                }
            }
        }
        c
    }

    fn rmw(&mut self, v: Value, op: Rmw, ptr: Value, val: Value) {
        let ty = self.f.ty(val);
        self.get(RCX, ptr);
        self.get(RDX, val);
        match op {
            Rmw::Xchg => {
                self.a.sized(ty, 0x87, RDX.0, Rm::M(RCX, 0));
                return self.put(v, RDX);
            }
            Rmw::Add | Rmw::Sub => {
                if op == Rmw::Sub {
                    self.a.op(None, true, &[0xf7], 3, Rm::R(RDX), false);
                }
                self.a.locked(ty, 0xc1, RDX, RCX);
                return self.put(v, RDX);
            }
            _ => {}
        }
        // rax: old value, r11: new value
        self.a.sized(ty, 0x8b, 0, Rm::M(RCX, 0));
        let again = self.a.label();
        self.a.bind(again);
        self.a.mov(R11, RAX);
        let alu = |s: &mut Self, o: u8| s.a.op(None, true, &[o], RDX.0, Rm::R(R11), false);
        match op {
            Rmw::And => alu(self, 0x21),
            Rmw::Or => alu(self, 0x09),
            Rmw::Xor => alu(self, 0x31),
            Rmw::Nand => {
                alu(self, 0x21);
                self.a.op(None, true, &[0xf7], 2, Rm::R(R11), false);
            }
            _ => {
                self.a.sized(ty, 0x39, RDX.0, Rm::R(RAX));
                let c = match op {
                    Rmw::SMax => Cc::L,
                    Rmw::SMin => Cc::G,
                    Rmw::UMax => Cc::B,
                    _ => Cc::A,
                };
                self.a.cmov(c, R11, Rm::R(RDX));
            }
        }
        self.a.locked(ty, 0xb1, R11, RCX);
        self.a.jcc(Cc::Ne, again);
        self.put(v, RAX);
    }

    fn call(&mut self, v: Value, callee: Callee, sig: &Sig, args: &[Value], pad: u32) {
        let (locs, stack) = arg_locs(sig);
        if stack > 0 {
            self.a.alu_imm(true, 5, RSP, stack);
        }
        for ((l, &x), p) in locs.iter().zip(args).zip(&sig.params) {
            let &ArgLoc::Stack(at) = l else { continue };
            match *p {
                Param::Val(Ty::V128) => {
                    let r = self.xreg(x, 0);
                    self.store_wide(false, Rm::M(RSP, at), r);
                }
                Param::Val(_) | Param::Lo128 | Param::Hi128 => {
                    let r = self.reg(x, RAX);
                    self.a.store64(RSP, at, r);
                }
                Param::ByVal { size, .. } => {
                    let from = self.reg(x, RDX);
                    let (size, tail) = (size as i32, if size > 128 { size as i32 % 16 } else { size as i32 });
                    if size > 128 {
                        // Whole 16-byte pieces from the last to the first.
                        self.a.mov_imm(RCX, (size - tail) as u64);
                        let again = self.a.label();
                        self.a.bind(again);
                        self.load_wide(false, 0, Rm::X(from, RCX, 0, -16));
                        self.store_wide(false, Rm::X(RSP, RCX, 0, at - 16), 0);
                        self.a.alu_imm(true, 5, RCX, 16);
                        self.a.jcc(Cc::Ne, again);
                    }
                    let done = size - tail;
                    self.copy(Rm::M(RSP, at + done), Rm::M(from, done), tail);
                }
            }
        }
        if let Callee::Ptr(p) = callee {
            self.get(R11, p);
        }
        let (mut moves, mut floats) = (vec![], 0);
        for (l, &x) in locs.iter().zip(args) {
            let to = match *l {
                ArgLoc::Int(r) => Place::R(r),
                ArgLoc::Float(n) => {
                    floats += 1;
                    if self.f.ty(x).is_wide() { Place::Y(n) } else { Place::X(n) }
                }
                ArgLoc::Stack(_) => continue,
            };
            moves.push(Move { to, from: self.source(x) });
        }
        self.shuffle(moves, RAX);
        for (l, &x) in locs.iter().zip(args) {
            // Clang and rustc expect small arguments extended to 32 bits.
            if let &ArgLoc::Int(r) = l
                && self.f.ty(x).size() < 4
            {
                self.a.zext(self.f.ty(x), r, Rm::R(r));
            }
        }
        self.leave_avx();
        // Variadic functions read the number of vector registers from al.
        if floats > 0 {
            self.a.mov_imm(RAX, floats)
        } else {
            self.a.bytes(&[0x31, 0xc0])
        }
        match callee {
            Callee::Sym(s) => self.a.call(Target::Sym(s)),
            Callee::Ptr(_) => self.a.op(None, false, &[0xff], 2, Rm::R(R11), false),
        }
        let end = self.a.label();
        self.a.bind(end);
        self.calls.push((end, pad));
        if stack > 0 {
            self.a.alu_imm(true, 0, RSP, stack);
        }
        let results = [(!sig.rets.is_empty()).then_some(v), self.plan.hi_of(v)];
        for (r, v) in ret_regs(&sig.rets).iter().zip(results) {
            match (r, v) {
                (RetReg::Int(r), Some(v)) => self.put(v, *r),
                (RetReg::Float(x), Some(v)) => self.putx(v, *x),
                _ => {}
            }
        }
    }
}

fn from_reg(m: Rm) -> Option<Reg> {
    if let Rm::R(r) = m { Some(r) } else { None }
}
