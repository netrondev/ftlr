//! SSA intermediate representation, modelled on FTLC's `src/ir/ir.h`.
//!
//! Deliberate differences from FTLC, all needed for Rust:
//! - instructions live in per-function arenas and are named by index, not pointer;
//! - `SymAddr` of a function is its real address (FTLC uses small dispatch ids);
//! - calls carry an explicit `Sig`, so crates can be compiled separately;
//! - atomics are ordinary operations.
//!
//! An integer narrower than 64 bits has undefined upper bits in its register:
//! each user extends when the upper bits matter.

mod pack;
mod print;
mod share;
pub mod vec;
mod verify;

pub use pack::Packed;
pub use share::{in_order, threads};
pub use verify::verify;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Ty {
    I8,
    I16,
    I32,
    I64,
    F32,
    F64,
    /// 16 or 32 opaque bytes in a vector register, for `Op::Vec`. The only constant is 0.
    V128,
    /// Never passed or returned. A function that has one runs only where AVX2 exists.
    V256,
}

impl Ty {
    pub const PTR: Ty = Ty::I64;
    pub fn size(self) -> u32 {
        match self {
            Ty::I8 => 1,
            Ty::I16 => 2,
            Ty::I32 | Ty::F32 => 4,
            Ty::I64 | Ty::F64 => 8,
            Ty::V128 => 16,
            Ty::V256 => 32,
        }
    }
    pub fn bits(self) -> u32 {
        self.size() * 8
    }
    /// Whether calls pass it in a vector register.
    pub fn is_xmm(self) -> bool {
        self.is_float() || self.is_wide()
    }
    pub fn is_wide(self) -> bool {
        matches!(self, Ty::V128 | Ty::V256)
    }
    pub fn is_float(self) -> bool {
        matches!(self, Ty::F32 | Ty::F64)
    }
}

macro_rules! id {
    ($($n:ident $p:literal),*) => {$(
        #[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub struct $n(pub u32);
        impl $n { pub fn idx(self) -> usize { self.0 as usize } }
        impl std::fmt::Debug for $n {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { write!(f, concat!($p, "{}"), self.0) }
        }
    )*};
}
id!(Value "v", Block "b", Sym "@");

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Bin {
    Add,
    Sub,
    Mul,
    SDiv,
    UDiv,
    SRem,
    URem,
    And,
    Or,
    Xor,
    Shl,
    Shr,
    Sar,
    Rotl,
    Rotr,
    /// High half of the unsigned 64-bit product.
    UMulHi,
    FAdd,
    FSub,
    FMul,
    FDiv,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Un {
    Neg,
    Not,
    Bswap,
    Clz,
    Ctz,
    Popcnt,
    FNeg,
    FAbs,
    FSqrt,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Cmp {
    Eq,
    Ne,
    Slt,
    Sle,
    Sgt,
    Sge,
    Ult,
    Ule,
    Ugt,
    Uge,
    /// Float comparisons: ordered, except `FNe`, which is true for NaN.
    FEq,
    FNe,
    FLt,
    FLe,
    FGt,
    FGe,
}

impl Cmp {
    pub fn is_float(self) -> bool {
        self as u8 >= Cmp::FEq as u8
    }
}

/// Conversions. Float-to-int, to 4 bytes (only signed) or 8, truncates; values outside of the range
/// become its limits, and NaN becomes 0.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Conv {
    SExt,
    ZExt,
    Trunc,
    SIToF,
    UIToF,
    FToSI,
    FToUI,
    FExt,
    FTrunc,
    Bitcast,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Ovf {
    SAdd,
    UAdd,
    SSub,
    USub,
    SMul,
    UMul,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Rmw {
    Xchg,
    Add,
    Sub,
    And,
    Nand,
    Or,
    Xor,
    SMax,
    SMin,
    UMax,
    UMin,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Param {
    Val(Ty),
    /// Passed as bytes on the stack; the value is the address of those bytes.
    ByVal {
        size: u32,
        align: u32,
    },
    /// The halves of a 128-bit integer, always adjacent: both in registers or both on the stack.
    Lo128,
    Hi128,
}

impl Param {
    /// Type of the value that stands for the parameter in the callee and the caller.
    pub fn ty(self) -> Ty {
        match self {
            Param::Val(t) => t,
            Param::ByVal { .. } => Ty::PTR,
            Param::Lo128 | Param::Hi128 => Ty::I64,
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Sig {
    pub params: Vec<Param>,
    /// At most two; the second is read with `Op::Hi`.
    pub rets: Vec<Ty>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Callee {
    Sym(Sym),
    Ptr(Value),
}

/// One x86 vector instruction: `op a, b` or `op a`. The type of the result, or for a result in a
/// general register that of `a`, gives the length.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub struct VecOp {
    /// Mandatory prefix: 0, 0x66, 0xf3 or 0xf2.
    pub prefix: u8,
    /// Opcode map: 1 for `0f`, 2 for `0f38`, 3 for `0f3a`.
    pub map: u8,
    pub op: u8,
    pub imm: Option<u8>,
    /// Extension of the opcode in place of a register, for shifts by an immediate.
    pub ext: Option<u8>,
}

impl VecOp {
    pub const fn new(prefix: u8, map: u8, op: u8) -> Self {
        VecOp { prefix, map, op, imm: None, ext: None }
    }
    pub const fn imm(self, k: u8) -> Self {
        VecOp { imm: Some(k), ..self }
    }
    /// Whether every processor has it; the others may only run where the program has asked.
    pub fn is_common(self) -> bool {
        let sse3 = matches!((self.prefix, self.op), (0xf2 | 0xf3, 0x12) | (0xf3, 0x16) | (0x66 | 0xf2, 0x7c | 0x7d | 0xd0) | (0xf2, 0xf0));
        self.map == 1 && !sse3
    }
    /// Moves a general register into the low lane and clears the others.
    pub const MOVD: VecOp = VecOp::new(0x66, 1, 0x6e);
    /// Collects the top bit of each byte.
    pub const MOVMSK: VecOp = VecOp::new(0x66, 1, 0xd7);
    pub const PCMPGTB: VecOp = VecOp::new(0x66, 1, 0x64);
}

#[derive(Clone, PartialEq, Debug)]
pub enum Op {
    Vec {
        code: VecOp,
        a: Value,
        b: Option<Value>,
    },
    /// Integer bits, or the bit pattern of a float when `ty` is a float.
    Const(u64),
    /// Any bits; each read may see different ones.
    Undef,
    Param(u32),
    Alloca {
        size: u64,
        align: u32,
    },
    SymAddr(Sym),
    /// Address of a thread-local symbol in the current thread.
    TlsAddr(Sym),
    Load(Value),
    /// An atomic or volatile load: never removed, merged or moved.
    AtomicLoad(Value),
    Store {
        ptr: Value,
        val: Value,
    },
    Bin(Bin, Value, Value),
    Un(Un, Value),
    Cmp(Cmp, Value, Value),
    Conv(Conv, Value),
    /// Whether the operation overflows its operands' type.
    Ovf(Ovf, Value, Value),
    Select {
        cond: Value,
        t: Value,
        f: Value,
    },
    /// `pad` is the number, from 1, of the block in `Pads` where a panic in it goes on; 0 for none.
    Call {
        callee: Callee,
        sig: Box<Sig>,
        args: Box<[Value]>,
        pad: u32,
    },
    /// Second result of a two-result call, or the success flag of a `CmpXchg`.
    Hi(Value),
    Phi(std::vec::Vec<(Block, Value)>),
    MemCopy {
        dst: Value,
        src: Value,
        len: Value,
    },
    MemMove {
        dst: Value,
        src: Value,
        len: Value,
    },
    MemSet {
        dst: Value,
        byte: Value,
        len: Value,
    },
    /// An atomic or volatile store; `fence` makes it sequentially consistent.
    AtomicStore {
        ptr: Value,
        val: Value,
        fence: bool,
    },
    AtomicRmw {
        op: Rmw,
        ptr: Value,
        val: Value,
    },
    CmpXchg {
        ptr: Value,
        expected: Value,
        new: Value,
    },
    Fence,
    /// Machine code with operands in fixed registers, named by hardware number. Each output is
    /// stored as 8 bytes at an address. The code may change only caller-saved registers.
    Raw {
        code: Box<[u8]>,
        ins: Box<[(u8, Value)]>,
        outs: Box<[(u8, Value)]>,
    },
    /// Notes in a byte of memory that only the blocks for panics read.
    Mark {
        ptr: Value,
        on: bool,
    },
    /// Tells the optimizer that a pointer is not null from here on; no machine code.
    NonZero(Value),
    /// Nobody needs what is in this `Alloca` any more. Only futures have it, until they are split.
    Gone(Value),
    /// The panic that led to a block of `Pads`; the first instruction there.
    Caught,
    /// Stops the program; unlike `Unreachable`, not a terminator.
    Trap,
    Br(Block),
    /// Goes to `body`. Ends the entry block of a function that has blocks for panics, so that these
    /// can be seen as following it: of other blocks they know only what is in memory. The flag
    /// tells that a panic ends in the block.
    Pads {
        body: Block,
        pads: Box<[(Block, bool)]>,
    },
    /// Goes on with a panic in the caller.
    Resume(Value),
    CondBr {
        cond: Value,
        t: Block,
        f: Block,
    },
    Switch {
        on: Value,
        cases: Box<[(u64, Block)]>,
        default: Block,
    },
    Ret(Box<[Value]>),
    /// In code that is polled: gives back `vals`, and goes on at `resume` in a later call, or at
    /// `drop` if it is destroyed first. The memory in `live` is still needed then.
    Suspend {
        vals: Box<[Value]>,
        live: Box<[Value]>,
        resume: Block,
        drop: Block,
    },
    Unreachable,
}

impl Op {
    pub fn is_terminator(&self) -> bool {
        matches!(self, Op::Br(_) | Op::CondBr { .. } | Op::Switch { .. } | Op::Ret(_) | Op::Unreachable | Op::Pads { .. } | Op::Resume(_) | Op::Suspend { .. })
    }

    /// Whether it must run even when its result is not used.
    pub fn has_effect(&self) -> bool {
        use Op::*;
        self.is_terminator()
            || matches!(
                self,
                AtomicLoad(_)
                    | Store { .. }
                    | Call { .. }
                    | MemCopy { .. }
                    | MemMove { .. }
                    | MemSet { .. }
                    | AtomicStore { .. }
                    | AtomicRmw { .. }
                    | CmpXchg { .. }
                    | Fence
                    | Raw { .. }
                    | Trap
                    | Mark { .. }
                    | NonZero(_)
                    | Gone(_)
                    | Caught
            )
    }

    pub fn for_each_operand(&self, mut f: impl FnMut(Value)) {
        use Op::*;
        match self {
            Const(_) | Undef | Param(_) | Alloca { .. } | SymAddr(_) | TlsAddr(_) | Fence | Trap | Br(_) | Unreachable | Caught | Pads { .. } => {}
            Load(a) | AtomicLoad(a) | Un(_, a) | Conv(_, a) | Hi(a) | Resume(a) | NonZero(a) | Gone(a) | Mark { ptr: a, .. } => f(*a),
            Vec { a, b, .. } => {
                f(*a);
                b.map(f);
            }
            Store { ptr, val } | AtomicStore { ptr, val, .. } | AtomicRmw { ptr, val, .. } => (f(*ptr), f(*val)).0,
            Bin(_, a, b) | Cmp(_, a, b) | Ovf(_, a, b) => (f(*a), f(*b)).0,
            Select { cond, t, f: e } => [*cond, *t, *e].into_iter().for_each(f),
            Call { callee, args, .. } => {
                if let Callee::Ptr(p) = callee {
                    f(*p);
                }
                args.iter().copied().for_each(f);
            }
            Phi(v) => v.iter().for_each(|x| f(x.1)),
            MemCopy { dst, src, len } | MemMove { dst, src, len } => [*dst, *src, *len].into_iter().for_each(f),
            MemSet { dst, byte, len } => [*dst, *byte, *len].into_iter().for_each(f),
            CmpXchg { ptr, expected, new } => [*ptr, *expected, *new].into_iter().for_each(f),
            CondBr { cond, .. } => f(*cond),
            Switch { on, .. } => f(*on),
            Ret(v) => v.iter().copied().for_each(f),
            Suspend { vals, live, .. } => vals.iter().chain(live).copied().for_each(f),
            Raw { ins, outs, .. } => ins.iter().chain(outs).for_each(|x| f(x.1)),
        }
    }

    pub fn for_each_operand_mut(&mut self, mut f: impl FnMut(&mut Value)) {
        use Op::*;
        match self {
            Const(_) | Undef | Param(_) | Alloca { .. } | SymAddr(_) | TlsAddr(_) | Fence | Trap | Br(_) | Unreachable | Caught | Pads { .. } => {}
            Load(a) | AtomicLoad(a) | Un(_, a) | Conv(_, a) | Hi(a) | Resume(a) | NonZero(a) | Gone(a) | Mark { ptr: a, .. } => f(a),
            Vec { a, b, .. } => {
                f(a);
                b.as_mut().map(f);
            }
            Store { ptr, val } | AtomicStore { ptr, val, .. } | AtomicRmw { ptr, val, .. } => (f(ptr), f(val)).0,
            Bin(_, a, b) | Cmp(_, a, b) | Ovf(_, a, b) => (f(a), f(b)).0,
            Select { cond, t, f: e } => [cond, t, e].into_iter().for_each(f),
            Call { callee, args, .. } => {
                if let Callee::Ptr(p) = callee {
                    f(p);
                }
                args.iter_mut().for_each(f);
            }
            Phi(v) => v.iter_mut().for_each(|x| f(&mut x.1)),
            MemCopy { dst, src, len } | MemMove { dst, src, len } => [dst, src, len].into_iter().for_each(f),
            MemSet { dst, byte, len } => [dst, byte, len].into_iter().for_each(f),
            CmpXchg { ptr, expected, new } => [ptr, expected, new].into_iter().for_each(f),
            CondBr { cond, .. } => f(cond),
            Switch { on, .. } => f(on),
            Ret(v) => v.iter_mut().for_each(f),
            Suspend { vals, live, .. } => vals.iter_mut().chain(live).for_each(f),
            Raw { ins, outs, .. } => ins.iter_mut().chain(outs).for_each(|x| f(&mut x.1)),
        }
    }

    pub fn for_each_successor(&self, mut f: impl FnMut(Block)) {
        match self {
            Op::Br(b) => f(*b),
            Op::Pads { body, pads } => {
                pads.iter().for_each(|p| f(p.0));
                f(*body);
            }
            Op::CondBr { t, f: e, .. } | Op::Suspend { resume: t, drop: e, .. } => (f(*t), f(*e)).0,
            Op::Switch { cases, default, .. } => {
                cases.iter().for_each(|c| f(c.1));
                f(*default);
            }
            _ => {}
        }
    }
    pub fn for_each_successor_mut(&mut self, mut f: impl FnMut(&mut Block)) {
        match self {
            Op::Br(b) => f(b),
            Op::Pads { body, pads } => {
                pads.iter_mut().for_each(|p| f(&mut p.0));
                f(body);
            }
            Op::CondBr { t, f: e, .. } | Op::Suspend { resume: t, drop: e, .. } => (f(t), f(e)).0,
            Op::Switch { cases, default, .. } => {
                cases.iter_mut().for_each(|c| f(&mut c.1));
                f(default);
            }
            _ => {}
        }
    }
}

#[derive(Clone, Debug)]
pub struct Inst {
    pub op: Op,
    /// `None` for instructions without a result.
    pub ty: Option<Ty>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Inline {
    #[default]
    Auto,
    Hint,
    Always,
    Never,
}

#[derive(Clone, Debug, Default)]
pub struct Function {
    pub sig: Sig,
    pub inline: Inline,
    /// The first parameters, as bits, whose addresses are certain not to be kept anywhere when this
    /// returns. The optimizer sets it when it is done with the function.
    pub lends: u32,
    pub insts: Vec<Inst>,
    /// Instructions of each block in order; block 0 is the entry.
    pub blocks: Vec<Vec<Value>>,
}

impl Function {
    pub fn new(sig: Sig) -> Self {
        Function { sig, ..Default::default() }
    }
    pub fn new_block(&mut self) -> Block {
        self.blocks.push(vec![]);
        Block(self.blocks.len() as u32 - 1)
    }
    pub fn push(&mut self, b: Block, op: Op, ty: Option<Ty>) -> Value {
        let v = Value(self.insts.len() as u32);
        self.insts.push(Inst { op, ty });
        self.blocks[b.idx()].push(v);
        v
    }
    pub fn inst(&self, v: Value) -> &Inst {
        &self.insts[v.idx()]
    }
    pub fn ty(&self, v: Value) -> Ty {
        self.inst(v).ty.expect("value without a type")
    }
}

/// Appends instructions to one block of a function.
pub struct Builder<'a> {
    pub f: &'a mut Function,
    pub at: Block,
}

impl<'a> Builder<'a> {
    pub fn new(f: &'a mut Function, at: Block) -> Self {
        Builder { f, at }
    }
    pub fn emit(&mut self, op: Op, ty: Ty) -> Value {
        self.f.push(self.at, op, Some(ty))
    }
    pub fn effect(&mut self, op: Op) -> Value {
        self.f.push(self.at, op, None)
    }
    pub fn iconst(&mut self, ty: Ty, v: i64) -> Value {
        self.emit(Op::Const(v as u64), ty)
    }
    pub fn f64(&mut self, v: f64) -> Value {
        self.emit(Op::Const(v.to_bits()), Ty::F64)
    }
    pub fn param(&mut self, k: u32) -> Value {
        let ty = self.f.sig.params[k as usize].ty();
        self.emit(Op::Param(k), ty)
    }
    pub fn bin(&mut self, op: Bin, a: Value, b: Value) -> Value {
        let ty = self.f.ty(a);
        self.emit(Op::Bin(op, a, b), ty)
    }
    pub fn un(&mut self, op: Un, a: Value) -> Value {
        let ty = self.f.ty(a);
        self.emit(Op::Un(op, a), ty)
    }
    pub fn cmp(&mut self, op: Cmp, a: Value, b: Value) -> Value {
        self.emit(Op::Cmp(op, a, b), Ty::I8)
    }
    pub fn conv(&mut self, op: Conv, a: Value, to: Ty) -> Value {
        self.emit(Op::Conv(op, a), to)
    }
    pub fn load(&mut self, ptr: Value, ty: Ty) -> Value {
        self.emit(Op::Load(ptr), ty)
    }
    pub fn store(&mut self, ptr: Value, val: Value) {
        self.effect(Op::Store { ptr, val });
    }
    pub fn call(&mut self, callee: Callee, sig: Sig, args: &[Value]) -> Value {
        let ty = sig.rets.first().copied();
        self.f.push(self.at, Op::Call { callee, sig: Box::new(sig), args: args.into(), pad: 0 }, ty)
    }
    pub fn br(&mut self, to: Block) {
        self.effect(Op::Br(to));
    }
    pub fn cond_br(&mut self, cond: Value, t: Block, f: Block) {
        self.effect(Op::CondBr { cond, t, f });
    }
    pub fn ret(&mut self, vals: &[Value]) {
        self.effect(Op::Ret(vals.into()));
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Linkage {
    Import,
    /// An import whose address is null when nothing defines it.
    ImportWeak,
    Local,
    Hidden,
    Export,
    Weak,
}

/// An 8-byte absolute address stored in a data object.
#[derive(Clone, Debug)]
pub struct DataReloc {
    pub at: u64,
    pub sym: Sym,
    pub addend: i64,
}

#[derive(Clone, Debug)]
pub struct Data {
    pub bytes: Vec<u8>,
    pub align: u32,
    pub writable: bool,
    pub tls: bool,
    pub relocs: Vec<DataReloc>,
}

#[derive(Clone, Debug)]
pub enum Def {
    None,
    Func(Box<Function>),
    /// A function that waits for its turn.
    Packed(Box<Packed>),
    Data(Box<Data>),
    /// A function that does the same as this one, which takes its place.
    Same(Sym),
}

impl Def {
    pub fn is_function(&self) -> bool {
        matches!(self, Def::Func(_) | Def::Packed(_))
    }
}

#[derive(Clone, Debug)]
pub struct Symbol {
    pub name: String,
    pub linkage: Linkage,
    /// Section to place it in, when not the usual one.
    pub section: Option<String>,
    pub def: Def,
}

#[derive(Clone, Debug, Default)]
pub struct Module {
    pub syms: Vec<Symbol>,
    /// The function that the unwinder asks what a panic does in one with `Op::Pads`.
    pub personality: Option<Sym>,
}

impl Module {
    /// The function that stands for this symbol, or the symbol itself.
    pub fn real(&self, mut s: Sym) -> Sym {
        while let Def::Same(t) = self.syms[s.idx()].def {
            s = t;
        }
        s
    }
    pub fn declare(&mut self, name: impl Into<String>, linkage: Linkage) -> Sym {
        self.syms.push(Symbol { name: name.into(), linkage, section: None, def: Def::None });
        Sym(self.syms.len() as u32 - 1)
    }
    pub fn define(&mut self, s: Sym, def: Def) {
        let sym = &mut self.syms[s.idx()];
        assert!(matches!(sym.def, Def::None), "{} defined twice", sym.name);
        assert!(!matches!(sym.linkage, Linkage::Import | Linkage::ImportWeak), "{} is an import", sym.name);
        sym.def = def;
    }
}

impl Function {
    /// Ends unfinished blocks and empties unreachable ones, dropping their phi inputs.
    pub fn prune(&mut self) {
        let mut live = vec![false; self.blocks.len()];
        let mut work = vec![Block(0)];
        live[0] = true;
        for b in 0..self.blocks.len() {
            let ended = self.blocks[b].last().is_some_and(|&v| self.inst(v).op.is_terminator());
            if !ended {
                self.push(Block(b as u32), Op::Unreachable, None);
            }
        }
        while let Some(b) = work.pop() {
            let last = *self.blocks[b.idx()].last().unwrap();
            self.insts[last.idx()].op.for_each_successor(|s| {
                if !std::mem::replace(&mut live[s.idx()], true) {
                    work.push(s);
                }
            });
        }
        for b in 0..self.blocks.len() {
            if !live[b] {
                self.blocks[b].clear();
                self.push(Block(b as u32), Op::Unreachable, None);
                continue;
            }
            for k in 0..self.blocks[b].len() {
                let v = self.blocks[b][k];
                let Op::Phi(inputs) = &mut self.insts[v.idx()].op else { break };
                inputs.retain(|i| live[i.0.idx()]);
            }
        }
    }
}
