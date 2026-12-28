//! Runs code while compiling, for constants and statics.
//!
//! Memory consists of pieces with made-up addresses: a tag, the number of the piece, and the
//! offset. A word of a result that looks like such an address becomes a reference to the piece.

use std::collections::HashMap;
use std::rc::Rc;

use ftl_ir::{Bin, Callee, Cmp, Conv, Data, DataReloc, Def, Function, Linkage, Op, Ovf, Rmw, Sym, Ty as I, Un, Value as V};
use ftl_syntax::Kind as K;
use ftl_types::items::Cx;
use ftl_types::tree::{E, Id};
use ftl_types::ty::*;

use crate::body::F;
use crate::{Item, Low};

const TAG: u64 = 0x5a;
const OFFSET: u64 = 1 << 28;

#[derive(Default)]
struct Piece {
    bytes: Vec<u8>,
    align: u32,
    /// The symbol that it is, if it has one.
    sym: Option<Sym>,
    /// Whether the bytes are there; those of symbols come when they are needed.
    ready: bool,
}
#[derive(Default)]
pub struct Memory {
    pieces: Vec<Piece>,
    of_sym: HashMap<Sym, u32>,
    code: HashMap<Sym, Rc<Function>>,
    steps: u64,
    depth: u32,
}

type R<T> = Result<T, String>;

fn address(piece: u32, at: u64) -> u64 {
    TAG << 56 | (piece as u64 + 1) << 28 | at
}
fn piece_of(a: u64) -> Option<(u32, u64)> {
    (a >> 56 == TAG && a >> 28 & 0xfffffff != 0).then(|| ((a >> 28 & 0xfffffff) as u32 - 1, a % OFFSET))
}
fn mask(ty: I) -> u64 {
    u64::MAX >> (64 - ty.bits().min(64))
}
fn sign(v: u64, ty: I) -> i64 {
    let n = 64 - ty.bits().min(64);
    (v << n) as i64 >> n
}

impl Memory {
    /// Notes a function as it is for constants.
    pub fn keep(&mut self, s: Sym, f: &Function) {
        self.code.entry(s).or_insert_with(|| Rc::new(Function::clone(f)));
    }
    fn new_piece(&mut self, size: u64, align: u32) -> u32 {
        self.pieces.push(Piece { bytes: vec![0; size as usize], align, sym: None, ready: true });
        self.pieces.len() as u32 - 1
    }
}

/// Runs `f` for the type checker while it is in the middle of a body. What it makes is thrown away.
fn aside<T>(c: &mut Cx, f: impl FnOnce(&mut Low) -> T) -> T {
    let old = (std::mem::take(&mut c.i), std::mem::take(&mut c.revealing));
    // SAFETY: `c` comes back before anybody sees it again. After a panic the program ends.
    let mut low = Low::empty(unsafe { std::ptr::read(c) });
    low.prepares = false;
    let Ok(out) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(&mut low))) else { std::process::exit(101) };
    let Low { c: back, .. } = low;
    unsafe { std::ptr::write(c, back) };
    (c.i, c.revealing) = old;
    out
}
/// Lets the type checker ask for constants such as `Named<{ hash("name") }>`, on which impls depend,
/// and for what closures capture, which tells whether they are `Copy`.
pub fn answer_questions() {
    let number = |c: &mut Cx, n: u32, args: List| {
        aside(c, |low| {
            let v = low.known_value(Item::Anon(n, args));
            v.filter(|_| low.problems.is_empty())
        })
    };
    let captured = |c: &mut Cx, n: u32| aside(c, |low| low.captures_of(n).list.iter().map(|c| low.kept_type(c)).collect());
    let _ = ftl_types::value::ANSWERS.set(ftl_types::value::Answers { number, captured });
}

impl Low<'_> {
    /// Makes the data of a constant, static or part of a body.
    pub fn evaluate(&mut self, s: Sym, i: &Item) {
        let f = self.function(i);
        let of = self.source(i).unwrap();
        let t = self.mono(of.ret, of.args);
        let l = self.layout(t);
        let piece = self.interp.new_piece(l.size, l.align);
        if self.interp.depth == 0 {
            self.interp.steps = 0;
        }
        let first = matches!(l.abi, crate::Abi::Memory);
        let given: Vec<u64> = if first { vec![address(piece, 0)] } else { vec![] };
        let r = self.run(&f, &given).and_then(|r| {
            match l.abi {
                crate::Abi::One(i) => self.write(address(piece, 0), i, r[0])?,
                crate::Abi::Two(a, b, at) => {
                    self.write(address(piece, 0), a, r[0])?;
                    self.write(address(piece, at as u64), b, r[1])?;
                }
                _ => {}
            }
            Ok(())
        });
        if let Err(e) = r {
            self.problem(&format!("a constant: {e}"));
        }
        let (mut writable, mut tls) = (false, false);
        if let Item::Static(d) = *i {
            let def = self.c.r.defs[d as usize];
            let ast = self.c.r.ast(def.ast);
            let is_mut = ast.list(ast.nodes[def.node as usize].a)[3] != 0;
            writable = is_mut || !self.is_frozen(t);
            tls = self.attribute(d, "thread_local").is_some();
        }
        self.interp.pieces[piece as usize].sym = Some(s);
        self.interp.of_sym.entry(s).or_insert(piece);
        self.settle_piece(piece, s, writable, tls);
    }
    /// The value of a constant that is a number.
    pub fn known_value(&mut self, i: Item) -> Option<u128> {
        let of = self.source(&i)?;
        let t = self.mono(of.ret, of.args);
        let s = self.sym(i);
        self.make(s);
        let x = self.data(s)?;
        let mut b = [0; 16];
        let n = x.bytes.len().min(16);
        b[..n].copy_from_slice(&x.bytes[..n]);
        // With its sign, as other discriminants have.
        if matches!(self.c.t.kind(t), Kind::Prim(3..=8)) && n > 0 && b[n - 1] >> 7 != 0 {
            b[n..].fill(0xff);
        }
        Some(u128::from_le_bytes(b))
    }
    /// Whether a value never changes behind a shared reference.
    fn is_frozen(&mut self, t: Ty) -> bool {
        match self.c.t.kind(t) {
            Kind::Adt(d, _) if d == self.c.lang.unsafe_cell => false,
            Kind::Adt(d, args) => match self.c.r.defs[d as usize].kind {
                K::Enum => self.variants(d).into_iter().all(|v| self.field_types(v, args).into_iter().all(|t| self.is_frozen(t))),
                _ => self.field_types(d, args).into_iter().all(|t| self.is_frozen(t)),
            },
            Kind::Array(t, _) | Kind::Slice(t) => self.is_frozen(t),
            Kind::Tuple(l) => self.c.t.get(l).to_vec().into_iter().all(|t| self.is_frozen(t)),
            Kind::Closure(..) => self.captures(t).into_iter().all(|c| self.is_frozen(c.ty)),
            _ => true,
        }
    }
    /// Turns a piece into data; what it refers to becomes data as well.
    fn settle_piece(&mut self, piece: u32, s: Sym, writable: bool, tls: bool) {
        let p = &self.interp.pieces[piece as usize];
        let (mut bytes, align) = (p.bytes.clone(), p.align);
        let mut relocs = vec![];
        for at in (0..bytes.len() / 8).map(|k| k * 8) {
            let word = u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap());
            let Some((q, off)) = piece_of(word) else { continue };
            if q as usize >= self.interp.pieces.len() {
                continue;
            }
            let sym = match self.interp.pieces[q as usize].sym {
                Some(s) => s,
                None => {
                    let s = self.sym(Item::Anonymous(q));
                    self.interp.pieces[q as usize].sym = Some(s);
                    self.interp.of_sym.insert(s, q);
                    self.settle_piece(q, s, writable, false);
                    s
                }
            };
            bytes[at..at + 8].fill(0);
            relocs.push(DataReloc { at: at as u64, sym, addend: off as i64 });
        }
        let sym = &mut self.m.syms[s.idx()];
        if sym.linkage == Linkage::Import {
            sym.linkage = Linkage::Local;
        }
        sym.def = Def::Data(Box::new(Data { bytes, align: align.max(1), writable, tls, relocs }));
    }
    fn piece_for(&mut self, s: Sym) -> u32 {
        if let Some(&p) = self.interp.of_sym.get(&s) {
            return p;
        }
        self.interp.pieces.push(Piece { bytes: vec![], align: 1, sym: Some(s), ready: false });
        let p = self.interp.pieces.len() as u32 - 1;
        self.interp.of_sym.insert(s, p);
        p
    }
    /// The bytes that an address means.
    fn bytes(&mut self, a: u64, n: u64) -> R<&mut [u8]> {
        if n == 0 {
            return Ok(&mut []);
        }
        let Some((p, at)) = piece_of(a) else { return Err(format!("it uses the address {a:#x}")) };
        if p as usize >= self.interp.pieces.len() {
            return Err("it uses an address of nothing".into());
        }
        if !self.interp.pieces[p as usize].ready {
            let s = self.interp.pieces[p as usize].sym.unwrap();
            self.make(s);
            let Some(d) = self.data(s) else { return Err(format!("it reads {}", self.m.syms[s.idx()].name)) };
            let (mut bytes, relocs) = (d.bytes.clone(), d.relocs.clone());
            for r in relocs {
                let q = self.piece_for(r.sym);
                bytes[r.at as usize..r.at as usize + 8].copy_from_slice(&(address(q, 0) + r.addend as u64).to_le_bytes());
            }
            let p = &mut self.interp.pieces[p as usize];
            p.bytes = bytes;
            p.ready = true;
        }
        let p = &mut self.interp.pieces[p as usize];
        let len = p.bytes.len();
        p.bytes.get_mut(at as usize..(at + n) as usize).ok_or_else(|| format!("it uses byte {at} of {len}"))
    }
    fn read(&mut self, a: u64, ty: I) -> R<u64> {
        let b = self.bytes(a, ty.size() as u64)?;
        let mut x = [0; 8];
        x[..b.len()].copy_from_slice(b);
        Ok(u64::from_le_bytes(x))
    }
    fn write(&mut self, a: u64, ty: I, v: u64) -> R<()> {
        let n = ty.size() as usize;
        self.bytes(a, n as u64)?.copy_from_slice(&v.to_le_bytes()[..n]);
        Ok(())
    }
    fn run_sym(&mut self, s: Sym, args: &[u64]) -> R<[u64; 2]> {
        if s == self.in_const {
            let &[size, align] = args else { return Ok([1, 0]) };
            if size >= OFFSET {
                return Err("it needs too much memory".into());
            }
            return Ok([address(self.interp.new_piece(size, align as u32), 0), 0]);
        }
        if let Some(f) = self.interp.code.get(&s) {
            let f = f.clone();
            return self.run(&f, args);
        }
        if let Some(f) = self.as_made(s) {
            let f = Rc::new(f);
            self.interp.code.insert(s, f.clone());
            return self.run(&f, args);
        }
        self.make(s);
        if let Def::Func(f) = &self.m.syms[s.idx()].def {
            let f = Rc::new(ftl_ir::Function::clone(f));
            self.interp.code.insert(s, f.clone());
            return self.run(&f, args);
        }
        if let Def::Packed(p) = &self.m.syms[s.idx()].def {
            let f = Rc::new(p.unpack());
            self.interp.code.insert(s, f.clone());
            return self.run(&f, args);
        }
        let name = self.m.syms[s.idx()].name.clone();
        match name.as_str() {
            "memcmp" | "bcmp" => {
                let x = self.bytes(args[0], args[2])?.to_vec();
                let y = self.bytes(args[1], args[2])?;
                Ok([x.as_slice().cmp(y) as i32 as u32 as u64, 0])
            }
            "strlen" => {
                let mut n = 0;
                while self.read(args[0] + n, I::I8)? != 0 {
                    n += 1;
                }
                Ok([n, 0])
            }
            "__udivti3" | "__umodti3" | "__divti3" | "__modti3" => {
                let x = args[0] as u128 | (args[1] as u128) << 64;
                let y = args[2] as u128 | (args[3] as u128) << 64;
                let r = match name.as_str() {
                    "__udivti3" => x.checked_div(y),
                    "__umodti3" => x.checked_rem(y),
                    // The smallest number by -1 is itself, which `checked_mul` relies on.
                    "__divti3" if y != 0 => Some((x as i128).wrapping_div(y as i128) as u128),
                    "__modti3" if y != 0 => Some((x as i128).wrapping_rem(y as i128) as u128),
                    _ => None,
                };
                let r = r.ok_or("it divides by zero")?;
                Ok([r as u64, (r >> 64) as u64])
            }
            "__floattidf" | "__floatuntidf" | "__floattisf" | "__floatuntisf" => {
                let x = args[0] as u128 | (args[1] as u128) << 64;
                let r = match name.as_str() {
                    "__floattidf" => (x as i128 as f64).to_bits(),
                    "__floatuntidf" => (x as f64).to_bits(),
                    "__floattisf" => (x as i128 as f32).to_bits() as u64,
                    _ => (x as f32).to_bits() as u64,
                };
                Ok([r, 0])
            }
            "__fixdfti" | "__fixunsdfti" | "__fixsfti" | "__fixunssfti" => {
                let x = if name.contains("df") { f64::from_bits(args[0]) } else { f32::from_bits(args[0] as u32) as f64 };
                let r = if name.contains("uns") { x as u128 } else { x as i128 as u128 };
                Ok([r as u64, (r >> 64) as u64])
            }
            _ => match in_c(&name, args) {
                Some(r) => Ok([r, 0]),
                None => Err(format!("it calls {name}")),
            },
        }
    }
    fn run(&mut self, f: &Function, args: &[u64]) -> R<[u64; 2]> {
        self.interp.depth += 1;
        let r = if self.interp.depth > 300 { Err("it goes too deep".into()) } else { self.run_inner(f, args) };
        self.interp.depth -= 1;
        r
    }
    fn run_inner(&mut self, f: &Function, args: &[u64]) -> R<[u64; 2]> {
        let mut vals = vec![0u64; f.insts.len()];
        let mut highs: HashMap<V, u64> = HashMap::new();
        // The values of 16 bytes.
        let mut wide: HashMap<V, [u8; 16]> = HashMap::new();
        let (mut at, mut from) = (0usize, 0usize);
        loop {
            let mut next = None;
            // All of them change at once, as one may be what another was.
            let phis: Vec<(V, V)> = f.blocks[at]
                .iter()
                .map_while(|&v| if let Op::Phi(l) = &f.insts[v.idx()].op { Some((v, l)) } else { None })
                .filter_map(|(v, l)| Some((v, l.iter().find(|p| p.0.idx() == from)?.1)))
                .collect();
            let new: Vec<(u64, Option<[u8; 16]>)> = phis.iter().map(|p| (vals[p.1.idx()], wide.get(&p.1).copied())).collect();
            for (&(v, _), (x, w)) in phis.iter().zip(new) {
                vals[v.idx()] = x;
                w.map(|w| wide.insert(v, w));
            }
            for &v in &f.blocks[at] {
                self.interp.steps += 1;
                if self.interp.steps > 200_000_000 {
                    return Err("it takes too long".into());
                }
                let x = |v: V| vals[v.idx()];
                let i = f.insts[v.idx()].ty.unwrap_or(I::I64);
                let of = |v: V| f.insts[v.idx()].ty.unwrap_or(I::I64);
                let out = match &f.insts[v.idx()].op {
                    Op::Const(c) => *c,
                    Op::Undef => 0,
                    Op::Param(k) => args[*k as usize],
                    Op::Alloca { size, align } => address(self.interp.new_piece(*size, *align), 0),
                    Op::SymAddr(s) => address(self.piece_for(*s), 0),
                    Op::Load(p) if i == I::V128 => {
                        let b = self.bytes(x(*p), 16)?;
                        wide.insert(v, std::array::from_fn(|k| b[k]));
                        0
                    }
                    Op::Store { ptr, val } if of(*val) == I::V128 => {
                        let b = wide.get(val).copied().unwrap_or_default();
                        self.bytes(x(*ptr), 16)?.copy_from_slice(&b);
                        0
                    }
                    Op::Vec { code, a, b } => {
                        let of_16 = |v: V| match of(v) {
                            I::V128 => wide.get(&v).copied().unwrap_or_default(),
                            _ => (x(v) as u128).to_le_bytes(),
                        };
                        let r = ftl_ir::vec::evaluate(*code, of_16(*a), b.map(of_16)).ok_or("it does what only a program can")?;
                        if i == I::V128 {
                            wide.insert(v, r);
                        }
                        u128::from_le_bytes(r) as u64
                    }
                    Op::Load(p) | Op::AtomicLoad(p) => self.read(x(*p), i)?,
                    Op::Store { ptr, val } | Op::AtomicStore { ptr, val, .. } => {
                        self.write(x(*ptr), of(*val), x(*val))?;
                        0
                    }
                    Op::Bin(op, a, b) => binary(*op, x(*a), x(*b), i)?,
                    Op::Un(op, a) => unary(*op, x(*a), i),
                    Op::Cmp(op, a, b) => compare(*op, x(*a), x(*b), of(*a)) as u64,
                    Op::Conv(op, a) => convert(*op, x(*a), of(*a), i),
                    Op::Ovf(op, a, b) => overflows(*op, x(*a), x(*b), of(*a)) as u64,
                    Op::Select { cond, t, f } => {
                        if x(*cond) as u8 != 0 {
                            x(*t)
                        } else {
                            x(*f)
                        }
                    }
                    Op::Call { callee, args, .. } => {
                        let given: Vec<u64> = args.iter().map(|&a| x(a)).collect();
                        let s = match callee {
                            Callee::Sym(s) => *s,
                            Callee::Ptr(p) => match piece_of(x(*p)).and_then(|p| self.interp.pieces.get(p.0 as usize)).and_then(|p| p.sym) {
                                Some(s) => s,
                                None => return Err("it calls something that is no function".into()),
                            },
                        };
                        let r = self.run_sym(s, &given)?;
                        highs.insert(v, r[1]);
                        r[0]
                    }
                    Op::Hi(a) => highs.get(a).copied().unwrap_or(0),
                    // Done above.
                    Op::Phi(_) => continue,
                    Op::MemCopy { dst, src, len } | Op::MemMove { dst, src, len } => {
                        let b = self.bytes(x(*src), x(*len))?.to_vec();
                        self.bytes(x(*dst), x(*len))?.copy_from_slice(&b);
                        0
                    }
                    Op::MemSet { dst, byte, len } => {
                        self.bytes(x(*dst), x(*len))?.fill(x(*byte) as u8);
                        0
                    }
                    Op::AtomicRmw { op, ptr, val } => {
                        let old = self.read(x(*ptr), i)?;
                        let new = match op {
                            Rmw::Xchg => x(*val),
                            Rmw::Add => old.wrapping_add(x(*val)),
                            Rmw::Sub => old.wrapping_sub(x(*val)),
                            Rmw::And => old & x(*val),
                            Rmw::Or => old | x(*val),
                            Rmw::Xor => old ^ x(*val),
                            _ => return Err("it uses an atomic operation".into()),
                        };
                        self.write(x(*ptr), i, new)?;
                        old
                    }
                    Op::CmpXchg { ptr, expected, new } => {
                        let old = self.read(x(*ptr), i)?;
                        let same = old == x(*expected) & mask(i);
                        if same {
                            self.write(x(*ptr), i, x(*new))?;
                        }
                        highs.insert(v, same as u64);
                        old
                    }
                    Op::Fence | Op::Mark { .. } | Op::NonZero(_) | Op::Gone(_) | Op::Caught => 0,
                    Op::Trap => return Err("it stops".into()),
                    Op::Br(b) => {
                        next = Some(b.idx());
                        0
                    }
                    Op::CondBr { cond, t, f } => {
                        next = Some(if x(*cond) as u8 != 0 { t.idx() } else { f.idx() });
                        0
                    }
                    Op::Switch { on, cases, default } => {
                        let k = x(*on) & mask(of(*on));
                        next = Some(cases.iter().find(|c| c.0 & mask(of(*on)) == k).map_or(default.idx(), |c| c.1.idx()));
                        0
                    }
                    Op::Ret(r) => {
                        let one = |k: usize| r.get(k).map_or(0, |&v| x(v));
                        return Ok([one(0), one(1)]);
                    }
                    Op::Pads { body, .. } => {
                        next = Some(body.idx());
                        0
                    }
                    Op::Unreachable | Op::Resume(_) | Op::Suspend { .. } => return Err("it panics".into()),
                    Op::TlsAddr(_) | Op::Raw { .. } => return Err("it does what only a program can".into()),
                };
                vals[v.idx()] = out & mask(i);
            }
            from = at;
            at = next.ok_or("a block without an end")?;
        }
    }

    /// Whether an expression is made once and for all when a reference to it is needed. What is in
    /// `whole` afterwards must not have to be destroyed.
    fn can_promote(&mut self, tree: &ftl_types::tree::Tree, id: Id, whole: &mut Vec<Id>) -> bool {
        let x = &tree.exprs[id as usize];
        match &x.e {
            E::Int(_) | E::Float(_) | E::Str(_) | E::Bytes(_) | E::CStr(_) | E::Fn | E::Param(_) => true,
            E::Adt(_, f, None) => f.iter().all(|f| self.can_promote(tree, f.1, whole)),
            E::Tuple(l) | E::Array(l) => l.iter().all(|&x| self.can_promote(tree, x, whole)),
            E::Ref(false, y) | E::Neg(y) | E::Not(y) | E::Coerce(y) | E::Repeat(y) => self.can_promote(tree, *y, whole),
            E::Const(..) | E::Ahead(_) => true,
            E::Call(f, l) => {
                let t = tree.exprs[*f as usize].ty;
                matches!(self.c.t.kind(t), Kind::FnDef(d, _) if self.c.r.defs[d as usize].kind != K::Fn || self.c.is_promotable(d))
                    && l.iter().all(|&x| self.can_promote(tree, x, whole))
            }
            E::Field(y, _) => {
                whole.push(*y);
                self.can_promote(tree, *y, whole)
            }
            E::Cast(y) => matches!(self.c.t.kind(tree.exprs[*y as usize].ty), Kind::Prim(_)) && self.can_promote(tree, *y, whole),
            E::Bin(k, a, b) => {
                (!matches!(k, K::Div | K::Rem) || matches!(tree.exprs[*b as usize].e, E::Int(n) if n.get() != 0))
                    && self.can_promote(tree, *a, whole)
                    && self.can_promote(tree, *b, whole)
            }
            _ => false,
        }
    }
    /// A function of `core::panicking::panic_const`.
    pub fn panic_const(&self, name: &str) -> Option<u32> {
        let n = self.c.r.s.names.find(name.as_bytes())?;
        let around = self.c.r.defs[self.c.lang.panic_bounds_check as usize].krate;
        (1..self.c.r.defs.len() as u32).find(|&d| {
            let x = &self.c.r.defs[d as usize];
            x.name == n && x.kind == K::Fn && x.krate == around
        })
    }
    /// A function in an impl of a type itself.
    pub fn inherent(&self, of: u32, name: &str) -> u32 {
        let Some(n) = self.c.r.s.names.find(name.as_bytes()) else { return 0 };
        self.c.inherent.get(&(of, n)).and_then(|v| v.first().copied()).unwrap_or(0)
    }
}

impl F<'_, '_> {
    /// The data of an expression that is the same each time.
    pub fn promoted(&mut self, id: Id) -> Option<Sym> {
        let tree = self.tree.clone();
        let mut whole = vec![];
        if !self.l.can_promote(&tree, id, &mut whole) {
            return None;
        }
        for x in whole {
            let t = self.ty(x);
            if self.l.needs_drop(t) {
                return None;
            }
        }
        let t = self.ty(id);
        if self.l.needs_drop(t) || !self.l.is_frozen(t) {
            return None;
        }
        let s = self.l.sym(Item::Promoted(tree.number, id, self.args));
        self.l.make(s);
        Some(s)
    }
    /// Where a call is, for functions with `#[track_caller]`: the place of the call of this one, if it
    /// is such a function too.
    pub fn place_of_call(&mut self) -> V {
        if let Some(v) = self.caller {
            return v;
        }
        let place = match self.tree.at.binary_search_by_key(&self.here, |p| p.0) {
            Ok(k) => (self.tree.at[k].1, self.tree.at[k].2),
            Err(_) => {
                let def = self.l.c.r.defs[self.tree.owner as usize];
                (def.ast, def.node)
            }
        };
        let s = self.location(place);
        self.emit(Op::SymAddr(s), I::I64)
    }
    /// Notes what could not be made, with its place in the source.
    pub fn problem(&mut self, what: &str) {
        match self.tree.at.binary_search_by_key(&self.here, |p| p.0) {
            Ok(k) if !what.starts_with("not supported") => {
                let (file, line, column) = self.l.c.r.s.place_of(self.tree.at[k].1, self.tree.at[k].2);
                self.l.problem(&format!("{file}:{line}:{column}: not supported: {what}"));
            }
            _ => self.l.problem(what),
        }
    }
    /// The `Location` of a node.
    pub fn location(&mut self, (a, x): (u32, u32)) -> Sym {
        let (file, line, column) = self.l.c.r.s.place_of(a, x);
        let n = file.len() as u64;
        let mut text = file.as_bytes().to_vec();
        text.push(0);
        let key = Item::Foreign(format!("location {file}:{line}:{column}"));
        let s = self.l.sym(key);
        if let Def::None = self.l.m.syms[s.idx()].def {
            let d = self.l.c.lang.panic_location;
            let t = self.l.c.t.make(Kind::Adt(d, EMPTY));
            let l = self.layout(t);
            let text = self.l.sym(Item::Bytes(text.into()));
            let mut bytes = vec![0; l.size as usize];
            let mut put = |at: u64, b: &[u8]| bytes[at as usize..at as usize + b.len()].copy_from_slice(b);
            put(l.fields[0] + 8, &n.to_le_bytes());
            put(l.fields[1], &line.to_le_bytes());
            put(l.fields[2], &column.to_le_bytes());
            let relocs = vec![DataReloc { at: l.fields[0], sym: text, addend: 0 }];
            let sym = &mut self.l.m.syms[s.idx()];
            sym.linkage = Linkage::Local;
            sym.def = Def::Data(Box::new(Data { bytes, align: l.align, writable: false, tls: false, relocs }));
        }
        s
    }
}

/// The result of arithmetic. All that is not a number is written in the same way, as rustc does.
fn nan(v: u64, ty: I) -> u64 {
    match ty {
        I::F32 if f32::from_bits(v as u32).is_nan() => f32::NAN.to_bits() as u64,
        I::F64 if f64::from_bits(v).is_nan() => f64::NAN.to_bits(),
        _ => v,
    }
}

pub fn binary(op: Bin, a: u64, b: u64, ty: I) -> R<u64> {
    let (sa, sb) = (sign(a, ty), sign(b, ty));
    let n = (b & mask(ty)) as u32;
    let float = |f: fn(f64, f64) -> f64, g: fn(f32, f32) -> f32| {
        if ty == I::F32 {
            nan(g(f32::from_bits(a as u32), f32::from_bits(b as u32)).to_bits() as u64, ty)
        } else {
            nan(f(f64::from_bits(a), f64::from_bits(b)).to_bits(), ty)
        }
    };
    let bits = ty.bits();
    Ok(match op {
        Bin::Add => a.wrapping_add(b),
        Bin::Sub => a.wrapping_sub(b),
        Bin::Mul => a.wrapping_mul(b),
        Bin::SDiv => sa.checked_div(sb).ok_or("it divides by zero")? as u64,
        Bin::SRem => sa.checked_rem(sb).ok_or("it divides by zero")? as u64,
        Bin::UDiv => (a & mask(ty)).checked_div(b & mask(ty)).ok_or("it divides by zero")?,
        Bin::URem => (a & mask(ty)).checked_rem(b & mask(ty)).ok_or("it divides by zero")?,
        Bin::And => a & b,
        Bin::Or => a | b,
        Bin::Xor => a ^ b,
        Bin::Shl => a.wrapping_shl(n),
        Bin::Shr => (a & mask(ty)).wrapping_shr(n),
        Bin::Sar => sa.wrapping_shr(n) as u64,
        Bin::Rotl | Bin::Rotr => {
            let n = n % bits;
            let n = if op == Bin::Rotl { n } else { (bits - n) % bits };
            let a = a & mask(ty);
            if n == 0 { a } else { a << n | a >> (bits - n) }
        }
        Bin::UMulHi => ((a as u128 * b as u128) >> 64) as u64,
        Bin::FAdd => float(|a, b| a + b, |a, b| a + b),
        Bin::FSub => float(|a, b| a - b, |a, b| a - b),
        Bin::FMul => float(|a, b| a * b, |a, b| a * b),
        Bin::FDiv => float(|a, b| a / b, |a, b| a / b),
    })
}
fn unary(op: Un, a: u64, ty: I) -> u64 {
    let x = a & mask(ty);
    let float = |f: fn(f64) -> f64| if ty == I::F32 { (f(f32::from_bits(a as u32) as f64) as f32).to_bits() as u64 } else { f(f64::from_bits(a)).to_bits() };
    match op {
        Un::Neg => a.wrapping_neg(),
        Un::Not => !a,
        Un::Bswap => x.swap_bytes() >> (64 - ty.bits()),
        Un::Clz => (x.leading_zeros() - (64 - ty.bits())) as u64,
        Un::Ctz => x.trailing_zeros().min(ty.bits()) as u64,
        Un::Popcnt => x.count_ones() as u64,
        Un::FNeg => float(|x| -x),
        Un::FAbs => float(f64::abs),
        Un::FSqrt => float(f64::sqrt),
    }
}
fn compare(op: Cmp, a: u64, b: u64, ty: I) -> bool {
    let (sa, sb, ua, ub) = (sign(a, ty), sign(b, ty), a & mask(ty), b & mask(ty));
    let f = |v: u64| if ty == I::F32 { f32::from_bits(v as u32) as f64 } else { f64::from_bits(v) };
    match op {
        Cmp::Eq => ua == ub,
        Cmp::Ne => ua != ub,
        Cmp::Slt => sa < sb,
        Cmp::Sle => sa <= sb,
        Cmp::Sgt => sa > sb,
        Cmp::Sge => sa >= sb,
        Cmp::Ult => ua < ub,
        Cmp::Ule => ua <= ub,
        Cmp::Ugt => ua > ub,
        Cmp::Uge => ua >= ub,
        Cmp::FEq => f(a) == f(b),
        Cmp::FNe => f(a) != f(b),
        Cmp::FLt => f(a) < f(b),
        Cmp::FLe => f(a) <= f(b),
        Cmp::FGt => f(a) > f(b),
        Cmp::FGe => f(a) >= f(b),
    }
}
pub fn convert(op: Conv, a: u64, from: I, to: I) -> u64 {
    let f = |v: u64| if from == I::F32 { f32::from_bits(v as u32) as f64 } else { f64::from_bits(v) };
    match op {
        Conv::SExt => sign(a, from) as u64,
        Conv::ZExt => a & mask(from),
        Conv::Trunc | Conv::Bitcast => a,
        Conv::SIToF if to == I::F32 => (sign(a, from) as f32).to_bits() as u64,
        Conv::SIToF => (sign(a, from) as f64).to_bits(),
        Conv::UIToF if to == I::F32 => ((a & mask(from)) as f32).to_bits() as u64,
        Conv::UIToF => ((a & mask(from)) as f64).to_bits(),
        Conv::FToSI if to == I::I32 => f(a) as i32 as u32 as u64,
        Conv::FToSI => f(a) as i64 as u64,
        Conv::FToUI => f(a) as u64,
        Conv::FExt => f(a).to_bits(),
        Conv::FTrunc => (f(a) as f32).to_bits() as u64,
    }
}
fn overflows(op: Ovf, a: u64, b: u64, ty: I) -> bool {
    let (sa, sb) = (sign(a, ty) as i128, sign(b, ty) as i128);
    let (ua, ub) = ((a & mask(ty)) as i128, (b & mask(ty)) as i128);
    let bits = ty.bits();
    let fits = |v: i128| v >= -(1i128 << (bits - 1)) && v < 1i128 << (bits - 1);
    let max = mask(ty) as i128;
    match op {
        Ovf::SAdd => !fits(sa + sb),
        Ovf::SSub => !fits(sa - sb),
        Ovf::SMul => !fits(sa * sb),
        Ovf::UAdd => ua + ub > max,
        Ovf::USub => ua < ub,
        Ovf::UMul => (ua as u128).wrapping_mul(ub as u128) > max as u128,
    }
}

/// What the functions of the C library for floats give that constants may use.
fn in_c(name: &str, args: &[u64]) -> Option<u64> {
    let x = |k: usize| args.get(k).map(|&v| f64::from_bits(v));
    let s = |k: usize| args.get(k).map(|&v| f32::from_bits(v as u32));
    let double = match name {
        "fmod" => Some(x(0)? % x(1)?),
        "floor" => Some(x(0)?.floor()),
        "ceil" => Some(x(0)?.ceil()),
        "trunc" => Some(x(0)?.trunc()),
        "round" => Some(x(0)?.round()),
        "rint" | "roundeven" => Some(x(0)?.round_ties_even()),
        "fma" => Some(x(0)?.mul_add(x(1)?, x(2)?)),
        _ => None,
    };
    let single = match name {
        "fmodf" => s(0)? % s(1)?,
        "floorf" => s(0)?.floor(),
        "ceilf" => s(0)?.ceil(),
        "truncf" => s(0)?.trunc(),
        "roundf" => s(0)?.round(),
        "rintf" | "roundevenf" => s(0)?.round_ties_even(),
        "fmaf" => s(0)?.mul_add(s(1)?, s(2)?),
        _ => return double.map(f64::to_bits),
    };
    Some(single.to_bits() as u64)
}
