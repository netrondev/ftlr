//! `BuilderMethods`: one builder appends to one block of one function.

use std::ops::Deref;
use std::rc::Rc;

use ftl_ir::{self as ir, Bin, Callee, Cmp, Conv, Def, Op, Ovf, Rmw, Sym, Ty as T, Un};
use rustc_abi::{Align, BackendRepr, HasDataLayout, Scalar, Signedness, Size, TargetDataLayout, WrappingRange};
use rustc_ast::expand::typetree::FncTree;
use rustc_codegen_ssa::MemFlags;
use rustc_codegen_ssa::common::{AtomicRmwBinOp, IntPredicate, RealPredicate, SynchronizationScope};
use rustc_codegen_ssa::mir::debuginfo::VariableKind;
use rustc_codegen_ssa::mir::operand::{OperandRef, OperandValue};
use rustc_codegen_ssa::mir::place::{PlaceRef, PlaceValue};
use rustc_codegen_ssa::traits::*;
use rustc_hir::def_id::DefId;
use rustc_middle::middle::codegen_fn_attrs::CodegenFnAttrs;
use rustc_middle::mir::coverage::CoverageKind;
use rustc_middle::ty::layout::{FnAbiError, FnAbiOfHelpers, FnAbiRequest, HasTyCtxt, HasTypingEnv, LayoutError, LayoutOfHelpers, TyAndLayout};
use rustc_middle::ty::{self, AtomicOrdering, Instance, Ty, TyCtxt};
use rustc_span::{BytePos, SourceFile, Span, Symbol, bug};
use rustc_target::callconv::{ArgAbi, FnAbi, PassMode};
use rustc_target::spec::{HasTargetSpec, HasX86AbiOpt, Target, X86Abi};

use crate::cx::{CodegenCx, PhiBuilder, SigId};
use crate::types::{FnSig, Sc, Type, Value, signed, vector_reg};

pub struct Builder<'a, 'tcx> {
    pub cx: &'a CodegenCx<'tcx>,
    pub f: Sym,
    at: ir::Block,
    pub span: Span,
}

impl<'a, 'tcx> Builder<'a, 'tcx> {
    pub fn func<R>(&self, g: impl FnOnce(&mut ir::Function) -> R) -> R {
        match &mut self.cx.m.borrow_mut().syms[self.f.idx()].def {
            Def::Func(f) => g(f),
            _ => bug!("not a function"),
        }
    }
    pub fn push(&mut self, op: Op, ty: Option<T>) -> ir::Value {
        self.func(|f| f.push(self.at, op, ty))
    }
    pub fn emit(&mut self, op: Op, ty: T) -> ir::Value {
        self.push(op, Some(ty))
    }
    pub fn effect(&mut self, op: Op) {
        self.push(op, None);
    }
    pub fn ty_of(&self, v: ir::Value) -> T {
        self.func(|f| f.ty(v))
    }
    pub fn block(&mut self) -> ir::Block {
        self.func(|f| f.new_block())
    }
    pub fn go(&mut self, b: ir::Block) {
        self.at = b;
    }

    pub fn has_feature(&self, name: &str) -> bool {
        let name = rustc_span::Symbol::intern(name);
        self.cx.features.borrow().get(&self.f).is_some_and(|f| f.contains(&name)) || self.cx.tcx.sess.rust_target_features.contains(&name)
    }

    /// Marks the loads and stores that `f` emits as ones the optimizer must leave alone.
    pub fn pinned<R>(&mut self, f: impl FnOnce(&mut Self) -> R) -> R {
        let from = self.func(|f| f.insts.len());
        let r = f(self);
        self.func(|f| {
            for i in &mut f.insts[from..] {
                match i.op {
                    Op::Load(p) => i.op = Op::AtomicLoad(p),
                    Op::Store { ptr, val } => i.op = Op::AtomicStore { ptr, val, fence: false },
                    _ => {}
                }
            }
        });
        r
    }

    /// Stack memory, reserved in the entry block so that it is available everywhere.
    pub fn temp(&mut self, size: u64, align: u64) -> ir::Value {
        self.func(|f| {
            let v = ir::Value(f.insts.len() as u32);
            // Rounded up because whole registers are loaded and stored.
            let op = Op::Alloca { size: size.next_multiple_of(16), align: align.max(1) as u32 };
            f.insts.push(ir::Inst { op, ty: Some(T::PTR) });
            f.blocks[0].insert(0, v);
            v
        })
    }

    /// Emits a trap for something not implemented; the warning names it.
    pub fn trap(&mut self, what: &str, ty: Type) -> Value {
        self.cx.unsupported(what, self.span);
        self.effect(Op::Trap);
        Value::Undef(ty)
    }

    /// The register holding a scalar that fits in one.
    pub fn one(&mut self, v: Value) -> ir::Value {
        match v {
            Value::One(_, x) => x,
            Value::Const(s, k) if !s.is_wide() => self.emit(Op::Const(k as u64), s.ir()),
            Value::Undef(Type::S(s)) if !s.is_wide() => self.emit(Op::Const(0), s.ir()),
            Value::Sym(_, s, at) => {
                let x = self.emit(Op::SymAddr(s), T::PTR);
                self.offset(x, at)
            }
            v => bug!("not a single register: {v:?}"),
        }
    }
    pub fn offset(&mut self, p: ir::Value, at: i64) -> ir::Value {
        if at == 0 {
            return p;
        }
        let k = self.emit(Op::Const(at as u64), T::I64);
        self.emit(Op::Bin(Bin::Add, p, k), T::PTR)
    }
    /// The registers of a wide scalar or a pair.
    pub fn two(&mut self, v: Value) -> (ir::Value, ir::Value) {
        match v {
            Value::Two(_, a, b) => (a, b),
            Value::Const(_, k) => (self.k64(k as u64), self.k64((k >> 64) as u64)),
            Value::Undef(Type::Pair(a, b)) => (self.emit(Op::Const(0), a.ir()), self.emit(Op::Const(0), b.ir())),
            Value::Undef(_) => (self.k64(0), self.k64(0)),
            v => bug!("not two registers: {v:?}"),
        }
    }
    /// The address of a copy of the value that nothing will write to.
    pub fn mem(&mut self, v: Value) -> ir::Value {
        if let Value::Mem(_, p) = v {
            return p;
        }
        if let Value::Lanes(_, k) = v
            && let Some(p) = self.cx.constant_lanes(k)
        {
            return self.emit(Op::SymAddr(p), T::PTR);
        }
        let p = self.temp(v.ty().size(), 16);
        self.store_at(v, p);
        p
    }
    /// Turns constants into registers, for use in another block.
    pub fn force(&mut self, v: Value) -> Value {
        match v.ty() {
            Type::Void => v,
            Type::S(s) if !s.is_wide() => Value::One(s, self.one(v)),
            t @ (Type::S(_) | Type::Pair(..)) => {
                let (a, b) = self.two(v);
                Value::Two(t, a, b)
            }
            t => Value::Mem(t, self.mem(v)),
        }
    }
    /// The same bits as another scalar type of the same width.
    pub fn retag(&mut self, v: Value, to: Sc) -> Value {
        match v {
            Value::Const(_, k) => Value::int(to, k),
            Value::Undef(_) => Value::Undef(Type::S(to)),
            Value::Sym(_, s, at) if !to.is_float() => Value::Sym(to, s, at),
            Value::Two(_, a, b) => Value::Two(Type::S(to), a, b),
            v => {
                let x = self.one(v);
                Value::One(to, self.fit(x, to.ir()))
            }
        }
    }

    /// Reads `n` < 8 bytes without touching the ones after them.
    fn gather(&mut self, p: ir::Value, n: u64) -> ir::Value {
        let (mut at, mut acc) = (0, None);
        for (size, ty) in [(4, T::I32), (2, T::I16), (1, T::I8)] {
            if n & size == 0 {
                continue;
            }
            let q = self.offset(p, at as i64);
            let x = self.emit(Op::Load(q), ty);
            let mut x = self.emit(Op::Conv(Conv::ZExt, x), T::I64);
            if let Some(acc) = acc {
                let k = self.k64(8 * at);
                x = self.emit(Op::Bin(Bin::Shl, x, k), T::I64);
                x = self.emit(Op::Bin(Bin::Or, acc, x), T::I64);
            }
            acc = Some(x);
            at += size;
        }
        acc.unwrap()
    }
    fn scatter(&mut self, x: ir::Value, p: ir::Value, n: u64) {
        let mut at = 0;
        let x = self.fit(x, T::I64);
        for (size, ty) in [(4, T::I32), (2, T::I16), (1, T::I8)] {
            if n & size == 0 {
                continue;
            }
            let k = self.k64(8 * at);
            let y = self.emit(Op::Bin(Bin::Shr, x, k), T::I64);
            let y = self.fit(y, ty);
            let q = self.offset(p, at as i64);
            self.effect(Op::Store { ptr: q, val: y });
            at += size;
        }
    }

    pub fn load_sc(&mut self, s: Sc, p: ir::Value) -> Value {
        match s.size() {
            n @ (1 | 2 | 4 | 8) => {
                debug_assert_eq!(s.ir().size() as u64, n);
                Value::One(s, self.emit(Op::Load(p), s.ir()))
            }
            n if n < 8 => {
                let x = self.gather(p, n);
                Value::One(s, self.fit(x, s.ir()))
            }
            n => {
                let lo = self.emit(Op::Load(p), T::I64);
                let q = self.offset(p, 8);
                let hi = if n == 16 { self.emit(Op::Load(q), T::I64) } else { self.gather(q, n - 8) };
                Value::Two(Type::S(s), lo, hi)
            }
        }
    }
    pub fn load_at(&mut self, ty: Type, p: ir::Value) -> Value {
        match ty {
            Type::Void => Value::Undef(ty),
            Type::S(s) => self.load_sc(s, p),
            Type::Pair(a, b) => {
                let x = self.load_sc(a, p);
                let q = self.offset(p, Type::pair_offset(a, b) as i64);
                let y = self.load_sc(b, q);
                self.pack(ty, x, y)
            }
            Type::Vec(..) | Type::Mem(_) => {
                let t = self.temp(ty.size(), 16);
                self.copy(t, p, ty.size());
                Value::Mem(ty, t)
            }
        }
    }
    fn pack(&mut self, ty: Type, x: Value, y: Value) -> Value {
        let (a, b) = (self.one(x), self.one(y));
        Value::Two(ty, a, b)
    }
    pub fn copy(&mut self, dst: ir::Value, src: ir::Value, n: u64) {
        if n > 0 {
            let len = self.k64(n);
            self.effect(Op::MemCopy { dst, src, len });
        }
    }
    pub fn store_at(&mut self, v: Value, p: ir::Value) {
        match (v, v.ty()) {
            (Value::Undef(_), _) | (_, Type::Void) => {}
            (Value::Lanes(_, k), Type::Vec(e, _)) => {
                let lanes = self.cx.lanes.borrow()[k as usize].clone();
                for (k, &x) in lanes.iter().enumerate() {
                    let q = self.offset(p, (k as u64 * e.size()) as i64);
                    self.store_at(x, q);
                }
            }
            (_, Type::S(s)) => match s.size() {
                1 | 2 | 4 | 8 => {
                    let val = self.one(v);
                    self.effect(Op::Store { ptr: p, val });
                }
                n if n < 8 => {
                    let x = self.one(v);
                    self.scatter(x, p, n);
                }
                n => {
                    let (lo, hi) = self.two(v);
                    self.effect(Op::Store { ptr: p, val: lo });
                    let q = self.offset(p, 8);
                    if n == 16 { self.effect(Op::Store { ptr: q, val: hi }) } else { self.scatter(hi, q, n - 8) }
                }
            },
            (_, Type::Pair(a, b)) => {
                let (x, y) = self.two(v);
                self.store_at(Value::One(a, x), p);
                let q = self.offset(p, Type::pair_offset(a, b) as i64);
                self.store_at(Value::One(b, y), q);
            }
            (_, t) => {
                let src = self.mem(v);
                self.copy(p, src, t.size());
            }
        }
    }

    fn sig(&self) -> Rc<FnSig> {
        self.cx.fn_sigs.borrow()[&self.f].clone()
    }
    /// Reads the incoming parameters, at the start of the entry block.
    fn params(&mut self) {
        let sig = self.sig();
        let mut n = 0;
        let mut next = |s: &mut Self| {
            n += 1;
            let ty = s.func(|f| f.sig.params[n as usize - 1].ty());
            s.emit(Op::Param(n - 1), ty)
        };
        let mut vals = vec![];
        for a in &sig.args {
            vals.push(match a.ty {
                Type::S(s) if s.is_wide() => {
                    let (lo, hi) = (next(self), next(self));
                    Value::Two(a.ty, lo, hi)
                }
                Type::S(s) => {
                    let x = next(self);
                    Value::One(s, self.fit(x, s.ir()))
                }
                Type::Pair(..) => {
                    let (x, y) = (next(self), next(self));
                    Value::Two(a.ty, x, y)
                }
                t => {
                    let x = next(self);
                    let p = self.temp(16, 16);
                    self.effect(Op::Store { ptr: p, val: x });
                    Value::Mem(t, p)
                }
            });
        }
        self.cx.params.borrow_mut().insert(self.f, Rc::new(vals));
        if sig.has_odd_floats() {
            self.trap("passing f16 and f128", Type::Void);
        }
    }

    pub fn call_sig(&mut self, sig: &FnSig, callee: Value, args: &[Value]) -> Value {
        if sig.has_odd_floats() {
            return self.trap("passing f16 and f128", sig.ret);
        }
        assert_eq!(sig.args.len(), args.len(), "arguments of {callee:?}: {sig:?}");
        let mut vals = vec![];
        for (a, &v) in sig.args.iter().zip(args) {
            match a.ty {
                Type::S(s) if s.is_wide() => {
                    let (x, y) = self.two(v);
                    vals.extend([x, y]);
                }
                Type::S(_) if a.sext => {
                    let v = self.resize(v, Sc::Int(32), true);
                    vals.push(self.one(v));
                }
                Type::S(_) => vals.push(self.one(v)),
                Type::Pair(..) => {
                    let (x, y) = self.two(v);
                    vals.extend([x, y]);
                }
                t => {
                    let p = self.mem(v);
                    vals.push(self.emit(Op::Load(p), vector_reg(t.size()).unwrap()));
                }
            }
        }
        let callee = match callee {
            Value::Sym(_, s, 0) => Callee::Sym(s),
            v => Callee::Ptr(self.one(v)),
        };
        let ir_sig = Box::new(sig.ir());
        let rets = ir_sig.rets.clone();
        let r = self.push(Op::Call { callee, sig: ir_sig, args: vals.into(), pad: 0 }, rets.first().copied());
        match sig.ret {
            _ if sig.indirect_ret => Value::Undef(Type::Void),
            Type::Void => Value::Undef(Type::Void),
            Type::S(s) if !s.is_wide() => Value::One(s, self.fit(r, s.ir())),
            t @ (Type::S(_) | Type::Pair(..)) => {
                let hi = self.emit(Op::Hi(r), rets[1]);
                Value::Two(t, r, hi)
            }
            t => {
                let p = self.temp(16, 16);
                self.effect(Op::Store { ptr: p, val: r });
                Value::Mem(t, p)
            }
        }
    }
    /// Calls a C function by name.
    pub fn call_c(&mut self, name: &str, args: &[Value], ret: Type) -> Value {
        let tys: Vec<Type> = args.iter().map(|a| a.ty()).collect();
        let s = self.cx.symbol(name, ir::Linkage::Import);
        self.call_sig(&FnSig::simple(&tys, ret), Value::Sym(Sc::Ptr, s, 0), args)
    }

    pub fn bin(&mut self, op: Bin, x: Value, y: Value) -> Value {
        let s = x.ty().sc();
        if s.is_float() {
            if !matches!(s, Sc::F32 | Sc::F64) {
                return self.trap("arithmetic on f16 and f128", x.ty());
            }
        } else if s.is_wide() {
            return self.wide_bin(op, x, y);
        }
        let (a, b) = (self.one(x), self.one(y));
        Value::One(s, self.emit(Op::Bin(op, a, b), s.ir()))
    }
    pub fn un(&mut self, op: Un, x: Value) -> Value {
        let s = x.ty().sc();
        if matches!(s, Sc::F16 | Sc::F128) {
            return self.trap("arithmetic on f16 and f128", x.ty());
        }
        let a = self.one(x);
        Value::One(s, self.emit(Op::Un(op, a), s.ir()))
    }
    fn fc(&mut self, op: Cmp, a: ir::Value, b: ir::Value) -> ir::Value {
        self.emit(Op::Cmp(op, a, b), T::I8)
    }
    pub fn flip(&mut self, v: ir::Value) -> ir::Value {
        let one = self.emit(Op::Const(1), T::I8);
        self.emit(Op::Bin(Bin::Xor, v, one), T::I8)
    }
    /// The wrapped result and an overflow flag.
    pub fn overflow(&mut self, op: OverflowOp, signed: bool, x: Value, y: Value) -> (Value, Value) {
        let s = x.ty().sc();
        if s.is_wide() {
            let (r, o) = self.wide_overflow(op, signed, x, y);
            return (r, Value::One(Sc::Bool, o));
        }
        let (bin, ovf) = match (op, signed) {
            (OverflowOp::Add, true) => (Bin::Add, Ovf::SAdd),
            (OverflowOp::Add, false) => (Bin::Add, Ovf::UAdd),
            (OverflowOp::Sub, true) => (Bin::Sub, Ovf::SSub),
            (OverflowOp::Sub, false) => (Bin::Sub, Ovf::USub),
            (OverflowOp::Mul, true) => (Bin::Mul, Ovf::SMul),
            (OverflowOp::Mul, false) => (Bin::Mul, Ovf::UMul),
        };
        let (a, b) = (self.one(x), self.one(y));
        let r = self.emit(Op::Bin(bin, a, b), s.ir());
        let o = self.emit(Op::Ovf(ovf, a, b), T::I8);
        (Value::One(s, r), Value::One(Sc::Bool, o))
    }
    fn frem_(&mut self, x: Value, y: Value) -> Value {
        match x.ty() {
            t @ Type::S(Sc::F32) => self.call_c("fmodf", &[x, y], t),
            t @ Type::S(Sc::F64) => self.call_c("fmod", &[x, y], t),
            t => self.trap("arithmetic on f16 and f128", t),
        }
    }
    fn local(&self, b: (Sym, ir::Block)) -> ir::Block {
        debug_assert_eq!(b.0, self.f);
        b.1
    }
}

impl<'a, 'tcx> Deref for Builder<'a, 'tcx> {
    type Target = CodegenCx<'tcx>;
    fn deref(&self) -> &CodegenCx<'tcx> {
        self.cx
    }
}
impl<'tcx> BackendTypes for Builder<'_, 'tcx> {
    type Function = Sym;
    type BasicBlock = (Sym, ir::Block);
    type Funclet = ();
    type PhiBuilder = PhiBuilder;
    type Value = Value;
    type Type = Type;
    type FunctionSignature = SigId;
    type DIScope = ();
    type DILocation = ();
    type DIVariable = ();
}
impl<'tcx> HasTyCtxt<'tcx> for Builder<'_, 'tcx> {
    fn tcx(&self) -> TyCtxt<'tcx> {
        self.cx.tcx
    }
}
impl HasDataLayout for Builder<'_, '_> {
    fn data_layout(&self) -> &TargetDataLayout {
        self.cx.data_layout()
    }
}
impl<'tcx> HasTypingEnv<'tcx> for Builder<'_, 'tcx> {
    fn typing_env(&self) -> ty::TypingEnv<'tcx> {
        self.cx.typing_env()
    }
}
impl HasTargetSpec for Builder<'_, '_> {
    fn target_spec(&self) -> &Target {
        self.cx.target_spec()
    }
}
impl HasX86AbiOpt for Builder<'_, '_> {
    fn x86_abi_opt(&self) -> X86Abi {
        self.cx.x86_abi_opt()
    }
}
impl<'tcx> LayoutOfHelpers<'tcx> for Builder<'_, 'tcx> {
    fn handle_layout_err(&self, err: LayoutError<'tcx>, span: Span, ty: Ty<'tcx>) -> ! {
        self.cx.handle_layout_err(err, span, ty)
    }
}
impl<'tcx> FnAbiOfHelpers<'tcx> for Builder<'_, 'tcx> {
    fn handle_fn_abi_err(&self, err: FnAbiError<'tcx>, span: Span, req: FnAbiRequest<'tcx>) -> ! {
        self.cx.handle_fn_abi_err(err, span, req)
    }
}

impl<'tcx> CoverageInfoBuilderMethods<'tcx> for Builder<'_, 'tcx> {
    fn add_coverage(&mut self, _: Instance<'tcx>, _: &CoverageKind) {}
}
impl<'tcx> DebugInfoBuilderMethods<'tcx> for Builder<'_, 'tcx> {
    fn dbg_scope_fn(&mut self, _: Instance<'tcx>, _: &FnAbi<'tcx, Ty<'tcx>>, _: Option<Sym>) {}
    fn dbg_create_lexical_block(&mut self, _: BytePos, _: ()) {}
    fn dbg_location_clone_with_discriminator(&mut self, _: (), _: u32) -> Option<()> {
        None
    }
    fn dbg_loc(&mut self, _: (), _: Option<()>, _: Span) {}
    fn extend_scope_to_file(&mut self, _: (), _: &SourceFile) {}
    fn create_dbg_var(&mut self, _: Symbol, _: Ty<'tcx>, _: (), _: VariableKind, _: Span) {}
    fn dbg_var_addr(&mut self, _: (), _: (), _: Value, _: Size, _: &[Size], _: &Option<std::ops::Range<Size>>) {}
    fn dbg_var_value(&mut self, _: (), _: (), _: Value, _: Size, _: &[Size], _: &Option<std::ops::Range<Size>>) {}
    fn set_dbg_loc(&mut self, _: ()) {}
    fn clear_dbg_loc(&mut self) {}
    fn insert_reference_to_gdb_debug_scripts_section_global(&mut self) {}
    fn set_var_name(&mut self, _: Value, _: &str) {}
}
impl StaticBuilderMethods for Builder<'_, '_> {
    fn get_static(&mut self, d: DefId) -> Value {
        let s = self.cx.static_symbol(d);
        if self.cx.is_thread_local(d) {
            return Value::One(Sc::Ptr, self.emit(Op::TlsAddr(s), T::PTR));
        }
        Value::Sym(Sc::Ptr, s, 0)
    }
}
impl AbiBuilderMethods for Builder<'_, '_> {
    fn get_param(&mut self, index: usize) -> Value {
        self.cx.params.borrow()[&self.f][index]
    }
}
impl<'tcx> ArgAbiBuilderMethods<'tcx> for Builder<'_, 'tcx> {
    fn store_fn_arg(&mut self, a: &ArgAbi<'tcx, Ty<'tcx>>, idx: &mut usize, dst: PlaceRef<'tcx, Value>) {
        let mut next = || {
            *idx += 1;
            self.cx.params.borrow()[&self.f][*idx - 1]
        };
        match a.mode {
            PassMode::Ignore => {}
            PassMode::Pair(..) => {
                let (x, y) = (next(), next());
                OperandValue::Pair(x, y).store(self, dst);
            }
            PassMode::IndirectUnsized { .. } => bug!("unsized argument"),
            _ => {
                let v = next();
                self.store_arg(a, v, dst);
            }
        }
    }
    fn store_arg(&mut self, a: &ArgAbi<'tcx, Ty<'tcx>>, val: Value, dst: PlaceRef<'tcx, Value>) {
        match &a.mode {
            PassMode::Ignore => {}
            PassMode::Indirect { .. } => OperandValue::Ref(PlaceValue::new_sized(val, a.layout.align)).store(self, dst),
            PassMode::Cast { .. } => {
                // The registers may hold more bytes than the type has.
                let t = self.temp(val.ty().size().max(a.layout.size.bytes()), 16);
                self.store_at(val, t);
                let p = self.one(dst.val.llval);
                self.copy(p, t, a.layout.size.bytes());
            }
            _ => OperandValue::Immediate(val).store(self, dst),
        }
    }
}

impl<'a, 'tcx> BuilderMethods<'a, 'tcx> for Builder<'a, 'tcx> {
    type CodegenCx = CodegenCx<'tcx>;

    fn build(cx: &'a CodegenCx<'tcx>, (f, at): (Sym, ir::Block)) -> Self {
        Builder { cx, f, at, span: rustc_span::DUMMY_SP }
    }
    fn cx(&self) -> &CodegenCx<'tcx> {
        self.cx
    }
    fn llbb(&self) -> (Sym, ir::Block) {
        (self.f, self.at)
    }
    fn set_span(&mut self, span: Span) {
        self.span = span;
    }
    fn append_block(cx: &'a CodegenCx<'tcx>, f: Sym, _: &str) -> (Sym, ir::Block) {
        let first = matches!(cx.m.borrow().syms[f.idx()].def, Def::None);
        if first {
            let sig = cx.fn_sigs.borrow()[&f].ir();
            cx.m.borrow_mut().define(f, Def::Func(Box::new(ir::Function::new(sig))));
        }
        let mut b = Self::build(cx, (f, ir::Block(0)));
        let at = b.block();
        if first {
            b.params();
        }
        (f, at)
    }
    fn append_sibling_block(&mut self, _: &str) -> (Sym, ir::Block) {
        (self.f, self.block())
    }
    fn switch_to_block(&mut self, b: (Sym, ir::Block)) {
        self.at = self.local(b);
    }

    fn ret_void(&mut self) {
        let vals = if self.sig().indirect_ret {
            let p = self.get_param(0);
            vec![self.one(p)]
        } else {
            vec![]
        };
        self.effect(Op::Ret(vals.into()));
    }
    fn ret(&mut self, v: Value) {
        let sig = self.sig();
        let vals = match sig.ret {
            Type::S(s) if !s.is_wide() => {
                let v = if !s.is_float() && s.bits() < 32 { self.resize(v, Sc::Int(32), sig.ret_sext) } else { v };
                vec![self.one(v)]
            }
            Type::S(_) | Type::Pair(..) => {
                let (a, b) = self.two(v);
                vec![a, b]
            }
            Type::Void => vec![],
            t => {
                let p = self.mem(v);
                vec![self.emit(Op::Load(p), vector_reg(t.size()).unwrap())]
            }
        };
        self.effect(Op::Ret(vals.into()));
    }
    fn br(&mut self, dest: (Sym, ir::Block)) {
        self.effect(Op::Br(dest.1));
    }
    fn br_with_phi<const N: usize>(&mut self, dest: (Sym, ir::Block), phis: [(&mut PhiBuilder, Value); N]) {
        for (phi, v) in phis {
            let v = self.force(v);
            phi.inputs.push((self.at, v));
        }
        self.br(dest);
    }
    fn cond_br(&mut self, cond: Value, t: (Sym, ir::Block), f: (Sym, ir::Block)) {
        if let Value::Const(_, k) = cond {
            return self.br(if k != 0 { t } else { f });
        }
        let cond = self.one(cond);
        self.effect(if t == f { Op::Br(t.1) } else { Op::CondBr { cond, t: t.1, f: f.1 } });
    }
    fn switch(&mut self, v: Value, other: (Sym, ir::Block), cases: impl ExactSizeIterator<Item = (u128, (Sym, ir::Block))>) {
        if !v.ty().sc().is_wide() {
            let on = self.one(v);
            let cases = cases.map(|(k, b)| (k as u64, b.1)).collect();
            return self.effect(Op::Switch { on, cases, default: other.1 });
        }
        let v = self.force(v);
        for (k, to) in cases {
            let cond = self.wide_cmp(IntPredicate::IntEQ, v, Value::Const(Sc::Int(128), k));
            let next = self.block();
            self.effect(Op::CondBr { cond, t: to.1, f: next });
            self.at = next;
        }
        self.br(other);
    }
    fn invoke(
        &mut self,
        ty: SigId,
        attrs: Option<&CodegenFnAttrs>,
        abi: Option<&FnAbi<'tcx, Ty<'tcx>>>,
        f: Value,
        slot: ReturnSlot<Value>,
        args: &[Value],
        then: (Sym, ir::Block),
        _: (Sym, ir::Block),
        funclet: Option<&()>,
        instance: Option<Instance<'tcx>>,
    ) -> Value {
        // Nothing unwinds yet: a panic aborts when it fails to find an unwind table.
        let r = self.call(ty, attrs, abi, f, slot, args, funclet, instance);
        self.br(then);
        r
    }
    fn unreachable(&mut self) {
        self.effect(Op::Unreachable);
    }
    fn unreachable_nonterminator(&mut self) {
        self.effect(Op::Trap);
    }

    fn add(&mut self, a: Value, b: Value) -> Value {
        self.bin(Bin::Add, a, b)
    }
    fn sub(&mut self, a: Value, b: Value) -> Value {
        self.bin(Bin::Sub, a, b)
    }
    fn mul(&mut self, a: Value, b: Value) -> Value {
        self.bin(Bin::Mul, a, b)
    }
    fn udiv(&mut self, a: Value, b: Value) -> Value {
        self.bin(Bin::UDiv, a, b)
    }
    fn exactudiv(&mut self, a: Value, b: Value) -> Value {
        self.bin(Bin::UDiv, a, b)
    }
    fn sdiv(&mut self, a: Value, b: Value) -> Value {
        self.bin(Bin::SDiv, a, b)
    }
    fn exactsdiv(&mut self, a: Value, b: Value) -> Value {
        self.bin(Bin::SDiv, a, b)
    }
    fn urem(&mut self, a: Value, b: Value) -> Value {
        self.bin(Bin::URem, a, b)
    }
    fn srem(&mut self, a: Value, b: Value) -> Value {
        self.bin(Bin::SRem, a, b)
    }
    fn shl(&mut self, a: Value, b: Value) -> Value {
        self.bin(Bin::Shl, a, b)
    }
    fn lshr(&mut self, a: Value, b: Value) -> Value {
        self.bin(Bin::Shr, a, b)
    }
    fn ashr(&mut self, a: Value, b: Value) -> Value {
        self.bin(Bin::Sar, a, b)
    }
    fn and(&mut self, a: Value, b: Value) -> Value {
        self.bin(Bin::And, a, b)
    }
    fn or(&mut self, a: Value, b: Value) -> Value {
        self.bin(Bin::Or, a, b)
    }
    fn xor(&mut self, a: Value, b: Value) -> Value {
        self.bin(Bin::Xor, a, b)
    }
    fn fadd(&mut self, a: Value, b: Value) -> Value {
        self.bin(Bin::FAdd, a, b)
    }
    fn fadd_fast(&mut self, a: Value, b: Value) -> Value {
        self.bin(Bin::FAdd, a, b)
    }
    fn fadd_algebraic(&mut self, a: Value, b: Value) -> Value {
        self.bin(Bin::FAdd, a, b)
    }
    fn fsub(&mut self, a: Value, b: Value) -> Value {
        self.bin(Bin::FSub, a, b)
    }
    fn fsub_fast(&mut self, a: Value, b: Value) -> Value {
        self.bin(Bin::FSub, a, b)
    }
    fn fsub_algebraic(&mut self, a: Value, b: Value) -> Value {
        self.bin(Bin::FSub, a, b)
    }
    fn fmul(&mut self, a: Value, b: Value) -> Value {
        self.bin(Bin::FMul, a, b)
    }
    fn fmul_fast(&mut self, a: Value, b: Value) -> Value {
        self.bin(Bin::FMul, a, b)
    }
    fn fmul_algebraic(&mut self, a: Value, b: Value) -> Value {
        self.bin(Bin::FMul, a, b)
    }
    fn fdiv(&mut self, a: Value, b: Value) -> Value {
        self.bin(Bin::FDiv, a, b)
    }
    fn fdiv_fast(&mut self, a: Value, b: Value) -> Value {
        self.bin(Bin::FDiv, a, b)
    }
    fn fdiv_algebraic(&mut self, a: Value, b: Value) -> Value {
        self.bin(Bin::FDiv, a, b)
    }
    fn frem(&mut self, a: Value, b: Value) -> Value {
        self.frem_(a, b)
    }
    fn frem_fast(&mut self, a: Value, b: Value) -> Value {
        self.frem_(a, b)
    }
    fn frem_algebraic(&mut self, a: Value, b: Value) -> Value {
        self.frem_(a, b)
    }
    fn neg(&mut self, v: Value) -> Value {
        let zero = Value::Const(v.ty().sc(), 0);
        self.sub(zero, v)
    }
    fn fneg(&mut self, v: Value) -> Value {
        self.un(Un::FNeg, v)
    }
    fn not(&mut self, v: Value) -> Value {
        // A bool stays 0 or 1: its mask is 1.
        let s = v.ty().sc();
        self.xor(v, Value::Const(s, s.mask()))
    }
    fn checked_binop(&mut self, op: OverflowOp, ty: Ty<'tcx>, a: Value, b: Value) -> (Value, Value) {
        self.overflow(op, signed(ty), a, b)
    }

    fn from_immediate(&mut self, v: Value) -> Value {
        if v.ty() == Type::S(Sc::Bool) { self.retag(v, Sc::Int(8)) } else { v }
    }
    fn to_immediate_scalar(&mut self, v: Value, s: Scalar) -> Value {
        if s.is_bool() { self.retag(v, Sc::Bool) } else { v }
    }
    fn alloca(&mut self, size: Size, align: Align) -> Value {
        Value::One(Sc::Ptr, self.temp(size.bytes(), align.bytes()))
    }
    fn alloca_with_ty(&mut self, l: TyAndLayout<'tcx>) -> Value {
        self.alloca(l.size, l.align)
    }
    fn load(&mut self, ty: Type, ptr: Value, _: Align) -> Value {
        let p = self.one(ptr);
        self.load_at(ty, p)
    }
    fn volatile_load(&mut self, ty: Type, ptr: Value, align: Align) -> Value {
        self.pinned(|s| s.load(ty, ptr, align))
    }
    fn atomic_load(&mut self, ty: Type, ptr: Value, _: AtomicOrdering, _: bool, size: Size) -> Value {
        assert!(size.bytes() <= 8, "atomic wider than the target allows");
        self.pinned(|s| s.load(ty, ptr, Align::ONE))
    }
    fn load_operand(&mut self, place: PlaceRef<'tcx, Value>) -> OperandRef<'tcx, Value> {
        let l = place.layout;
        if l.is_unsized() || place.val.llextra.is_some() {
            return OperandRef { val: OperandValue::Ref(place.val), layout: l, move_annotation: None };
        }
        if l.is_zst() {
            return OperandRef::zero_sized(l);
        }
        let val = match l.backend_repr {
            BackendRepr::Scalar(_) | BackendRepr::SimdVector { .. } => {
                let p = self.one(place.val.llval);
                OperandValue::Immediate(self.load_at(Type::immediate(l), p))
            }
            BackendRepr::ScalarPair { a, b, b_offset } => {
                let p = self.one(place.val.llval);
                let x = self.load_sc(Sc::of(a), p);
                let q = self.offset(p, b_offset.bytes() as i64);
                OperandValue::Pair(x, self.load_sc(Sc::of(b), q))
            }
            _ => OperandValue::Ref(place.val),
        };
        OperandRef { val, layout: l, move_annotation: None }
    }
    fn write_operand_repeatedly(&mut self, elem: OperandRef<'tcx, Value>, count: u64, dest: PlaceRef<'tcx, Value>) {
        if count == 0 {
            return;
        }
        let elem = OperandRef {
            val: match elem.val {
                OperandValue::Immediate(v) => OperandValue::Immediate(self.force(v)),
                OperandValue::Pair(a, b) => OperandValue::Pair(self.force(a), self.force(b)),
                v => v,
            },
            ..elem
        };
        let size = elem.layout.size.bytes();
        let start = self.one(dest.val.llval);
        let n = self.k64(size * count);
        let end = self.emit(Op::Bin(Bin::Add, start, n), T::PTR);
        let (from, body, done) = (self.at, self.block(), self.block());
        self.effect(Op::Br(body));
        self.at = body;
        let p = self.emit(Op::Phi(vec![(from, start)]), T::PTR);
        let align = dest.val.align.restrict_for_offset(elem.layout.size);
        elem.val.store(self, PlaceRef::new_sized_aligned(Value::One(Sc::Ptr, p), elem.layout, align));
        let next = self.offset(p, size as i64);
        let more = self.fc(Cmp::Ne, next, end);
        let back = self.at;
        self.func(|f| match &mut f.insts[p.idx()].op {
            Op::Phi(inputs) => inputs.push((back, next)),
            _ => unreachable!(),
        });
        self.effect(Op::CondBr { cond: more, t: body, f: done });
        self.at = done;
    }
    fn assume_integer_range(&mut self, _: Value, _: Type, _: WrappingRange) {}
    fn assume_nonnull(&mut self, _: Value) {}
    fn range_metadata(&mut self, _: Value, _: WrappingRange) {}
    fn nonnull_metadata(&mut self, _: Value) {}
    fn store_with_flags(&mut self, val: Value, ptr: Value, _: Align, flags: MemFlags) {
        let p = self.one(ptr);
        if flags.contains(MemFlags::VOLATILE) {
            self.pinned(|s| s.store_at(val, p));
        } else {
            self.store_at(val, p);
        }
    }
    fn atomic_store(&mut self, val: Value, ptr: Value, order: AtomicOrdering, _: bool, size: Size) {
        assert!(size.bytes() <= 8, "atomic wider than the target allows");
        let (ptr, val) = (self.one(ptr), self.one(val));
        self.effect(Op::AtomicStore { ptr, val, fence: matches!(order, AtomicOrdering::SeqCst) });
    }
    fn gep(&mut self, stride: Size, ptr: Value, index: Value) -> Value {
        if let Value::Const(_, k) = index {
            let at = (k as i64).wrapping_mul(stride.bytes() as i64);
            return match ptr {
                Value::Sym(s, sym, off) => Value::Sym(s, sym, off.wrapping_add(at)),
                p => {
                    let p = self.one(p);
                    Value::One(Sc::Ptr, self.offset(p, at))
                }
            };
        }
        let (p, mut i) = (self.one(ptr), self.one(index));
        if stride.bytes() != 1 {
            let k = self.k64(stride.bytes());
            i = self.emit(Op::Bin(Bin::Mul, i, k), T::I64);
        }
        Value::One(Sc::Ptr, self.emit(Op::Bin(Bin::Add, p, i), T::PTR))
    }
    fn ptr_mask(&mut self, ptr: Value, mask: Value) -> Value {
        self.and(ptr, mask)
    }

    fn trunc(&mut self, v: Value, to: Type) -> Value {
        self.resize(v, to.sc(), false)
    }
    fn zext(&mut self, v: Value, to: Type) -> Value {
        self.resize(v, to.sc(), false)
    }
    fn sext(&mut self, v: Value, to: Type) -> Value {
        self.resize(v, to.sc(), true)
    }
    fn fptoui_sat(&mut self, v: Value, to: Type) -> Value {
        self.float_to_int(v, to.sc(), false)
    }
    fn fptosi_sat(&mut self, v: Value, to: Type) -> Value {
        self.float_to_int(v, to.sc(), true)
    }
    fn fptoui(&mut self, v: Value, to: Type) -> Value {
        self.float_to_int(v, to.sc(), false)
    }
    fn fptosi(&mut self, v: Value, to: Type) -> Value {
        self.float_to_int(v, to.sc(), true)
    }
    fn uitofp(&mut self, v: Value, to: Type) -> Value {
        self.int_to_float(v, to.sc(), false)
    }
    fn sitofp(&mut self, v: Value, to: Type) -> Value {
        self.int_to_float(v, to.sc(), true)
    }
    fn fptrunc(&mut self, v: Value, to: Type) -> Value {
        if (v.ty(), to) != (Type::S(Sc::F64), Type::S(Sc::F32)) {
            return self.trap("arithmetic on f16 and f128", to);
        }
        let x = self.one(v);
        Value::One(Sc::F32, self.emit(Op::Conv(Conv::FTrunc, x), T::F32))
    }
    fn fpext(&mut self, v: Value, to: Type) -> Value {
        if (v.ty(), to) != (Type::S(Sc::F32), Type::S(Sc::F64)) {
            return self.trap("arithmetic on f16 and f128", to);
        }
        let x = self.one(v);
        Value::One(Sc::F64, self.emit(Op::Conv(Conv::FExt, x), T::F64))
    }
    fn ptrtoint(&mut self, v: Value, to: Type) -> Value {
        self.resize(v, to.sc(), false)
    }
    fn inttoptr(&mut self, v: Value, to: Type) -> Value {
        self.resize(v, to.sc(), false)
    }
    fn bitcast(&mut self, v: Value, to: Type) -> Value {
        match (v, to) {
            (_, Type::S(s)) if matches!(v.ty(), Type::S(_)) => self.retag(v, s),
            (Value::Mem(_, p), Type::Vec(..) | Type::Mem(_)) => Value::Mem(to, p),
            _ => {
                let p = self.mem(v);
                self.load_at(to, p)
            }
        }
    }
    fn intcast(&mut self, v: Value, to: Type, sign: Signedness) -> Value {
        self.resize(v, to.sc(), sign.is_signed())
    }
    fn pointercast(&mut self, v: Value, _: Type) -> Value {
        v
    }

    fn icmp(&mut self, p: IntPredicate, x: Value, y: Value) -> Value {
        if x.ty().sc().is_wide() {
            return Value::One(Sc::Bool, self.wide_cmp(p, x, y));
        }
        let op = match p {
            IntPredicate::IntEQ => Cmp::Eq,
            IntPredicate::IntNE => Cmp::Ne,
            IntPredicate::IntUGT => Cmp::Ugt,
            IntPredicate::IntUGE => Cmp::Uge,
            IntPredicate::IntULT => Cmp::Ult,
            IntPredicate::IntULE => Cmp::Ule,
            IntPredicate::IntSGT => Cmp::Sgt,
            IntPredicate::IntSGE => Cmp::Sge,
            IntPredicate::IntSLT => Cmp::Slt,
            IntPredicate::IntSLE => Cmp::Sle,
        };
        let (a, b) = (self.one(x), self.one(y));
        Value::One(Sc::Bool, self.fc(op, a, b))
    }
    fn fcmp(&mut self, p: RealPredicate, x: Value, y: Value) -> Value {
        use RealPredicate::*;
        if !matches!(x.ty(), Type::S(Sc::F32 | Sc::F64)) {
            return self.trap("arithmetic on f16 and f128", Type::S(Sc::Bool));
        }
        let (a, b) = (self.one(x), self.one(y));
        let (op, flip) = match p {
            RealPredicateFalse => return self.const_bool(false),
            RealPredicateTrue => return self.const_bool(true),
            RealOEQ => (Cmp::FEq, false),
            RealUNE => (Cmp::FNe, false),
            RealOGT => (Cmp::FGt, false),
            RealOGE => (Cmp::FGe, false),
            RealOLT => (Cmp::FLt, false),
            RealOLE => (Cmp::FLe, false),
            RealUGT => (Cmp::FLe, true),
            RealUGE => (Cmp::FLt, true),
            RealULT => (Cmp::FGe, true),
            RealULE => (Cmp::FGt, true),
            RealONE | RealUEQ | RealORD | RealUNO => {
                let (l, r, join) = match p {
                    RealONE | RealUEQ => (self.fc(Cmp::FLt, a, b), self.fc(Cmp::FGt, a, b), Bin::Or),
                    _ => (self.fc(Cmp::FEq, a, a), self.fc(Cmp::FEq, b, b), Bin::And),
                };
                let r = self.emit(Op::Bin(join, l, r), T::I8);
                let flip = matches!(p, RealUEQ | RealUNO);
                return Value::One(Sc::Bool, if flip { self.flip(r) } else { r });
            }
        };
        let r = self.fc(op, a, b);
        Value::One(Sc::Bool, if flip { self.flip(r) } else { r })
    }

    fn memcpy(&mut self, dst: Value, _: Align, src: Value, _: Align, n: Value, _: MemFlags, _: Option<FncTree>) {
        let (dst, src, len) = (self.one(dst), self.one(src), self.one(n));
        self.effect(Op::MemCopy { dst, src, len });
    }
    fn memmove(&mut self, dst: Value, _: Align, src: Value, _: Align, n: Value, _: MemFlags) {
        let (dst, src, len) = (self.one(dst), self.one(src), self.one(n));
        self.effect(Op::MemMove { dst, src, len });
    }
    fn memset(&mut self, dst: Value, byte: Value, n: Value, _: Align, _: MemFlags) {
        let (dst, byte, len) = (self.one(dst), self.one(byte), self.one(n));
        self.effect(Op::MemSet { dst, byte, len });
    }
    fn vscale(&mut self, _: Type) -> Value {
        bug!("scalable vectors do not exist on x86-64")
    }
    fn select(&mut self, cond: Value, t: Value, f: Value) -> Value {
        if let Value::Const(_, k) = cond {
            return if k != 0 { t } else { f };
        }
        let cond = self.one(cond);
        let pick = |s: &mut Self, t: ir::Value, f: ir::Value| {
            let ty = s.ty_of(t);
            s.emit(Op::Select { cond, t, f }, ty)
        };
        match t.ty() {
            Type::Void => t,
            Type::S(s) if !s.is_wide() => {
                let (a, b) = (self.one(t), self.one(f));
                Value::One(s, pick(self, a, b))
            }
            ty @ (Type::S(_) | Type::Pair(..)) => {
                let ((a, b), (c, d)) = (self.two(t), self.two(f));
                let (x, y) = (pick(self, a, c), pick(self, b, d));
                Value::Two(ty, x, y)
            }
            ty => {
                let (a, b) = (self.mem(t), self.mem(f));
                Value::Mem(ty, pick(self, a, b))
            }
        }
    }
    fn extract_element(&mut self, v: Value, i: Value) -> Value {
        let Type::Vec(e, _) = v.ty() else { bug!("not a vector: {v:?}") };
        let p = Value::One(Sc::Ptr, self.mem(v));
        let i = self.resize(i, Sc::Int(64), false);
        let p = self.gep(Size::from_bytes(e.size()), p, i);
        let p = self.one(p);
        self.load_sc(e, p)
    }
    fn vector_splat(&mut self, n: u64, x: Value) -> Value {
        let s = x.ty().sc();
        let ty = Type::Vec(s, n as u32);
        let (x, p) = (self.force(x), self.temp(ty.size(), 16));
        for k in 0..n {
            let q = self.offset(p, (k * s.size()) as i64);
            self.store_at(x, q);
        }
        Value::Mem(ty, p)
    }
    fn extract_value(&mut self, v: Value, i: u64) -> Value {
        let Type::Pair(a, b) = v.ty() else { bug!("not a pair: {v:?}") };
        let (x, y) = self.two(v);
        if i == 0 { Value::One(a, x) } else { Value::One(b, y) }
    }
    fn insert_value(&mut self, v: Value, x: Value, i: u64) -> Value {
        let (a, b) = self.two(v);
        let x = self.one(x);
        if i == 0 { Value::Two(v.ty(), x, b) } else { Value::Two(v.ty(), a, x) }
    }

    fn set_personality_fn(&mut self, _: Sym) {}
    fn cleanup_landing_pad(&mut self, _: Sym) -> (Value, Value) {
        (Value::Undef(Type::PTR), Value::Undef(Type::S(Sc::Int(32))))
    }
    fn filter_landing_pad(&mut self, _: Sym) {}
    fn resume(&mut self, _: Value, _: Value) {
        self.effect(Op::Unreachable);
    }
    fn cleanup_pad(&mut self, _: Option<Value>, _: &[Value]) {
        bug!("funclets are only for Windows")
    }
    fn cleanup_ret(&mut self, _: &(), _: Option<(Sym, ir::Block)>) {
        bug!("funclets are only for Windows")
    }
    fn catch_pad(&mut self, _: Value, _: &[Value]) {
        bug!("funclets are only for Windows")
    }
    fn catch_switch(&mut self, _: Option<Value>, _: Option<(Sym, ir::Block)>, _: &[(Sym, ir::Block)]) -> Value {
        bug!("funclets are only for Windows")
    }
    fn get_funclet_cleanuppad(&self, _: &()) -> Value {
        bug!("funclets are only for Windows")
    }

    fn atomic_cmpxchg(&mut self, dst: Value, cmp: Value, new: Value, _: AtomicOrdering, _: AtomicOrdering, _: bool) -> (Value, Value) {
        let s = cmp.ty().sc();
        assert!(!s.is_wide(), "atomic wider than the target allows");
        let (ptr, expected, new) = (self.one(dst), self.one(cmp), self.one(new));
        let old = self.emit(Op::CmpXchg { ptr, expected, new }, s.ir());
        let ok = self.emit(Op::Hi(old), T::I8);
        (Value::One(s, old), Value::One(Sc::Bool, ok))
    }
    fn atomic_rmw(&mut self, op: AtomicRmwBinOp, dst: Value, v: Value, _: AtomicOrdering, ret_ptr: bool) -> Value {
        let s = v.ty().sc();
        assert!(!s.is_wide(), "atomic wider than the target allows");
        let op = match op {
            AtomicRmwBinOp::AtomicXchg => Rmw::Xchg,
            AtomicRmwBinOp::AtomicAdd => Rmw::Add,
            AtomicRmwBinOp::AtomicSub => Rmw::Sub,
            AtomicRmwBinOp::AtomicAnd => Rmw::And,
            AtomicRmwBinOp::AtomicNand => Rmw::Nand,
            AtomicRmwBinOp::AtomicOr => Rmw::Or,
            AtomicRmwBinOp::AtomicXor => Rmw::Xor,
            AtomicRmwBinOp::AtomicMax => Rmw::SMax,
            AtomicRmwBinOp::AtomicMin => Rmw::SMin,
            AtomicRmwBinOp::AtomicUMax => Rmw::UMax,
            AtomicRmwBinOp::AtomicUMin => Rmw::UMin,
        };
        let (ptr, val) = (self.one(dst), self.one(v));
        let old = self.emit(Op::AtomicRmw { op, ptr, val }, s.ir());
        Value::One(if ret_ptr { Sc::Ptr } else { s }, old)
    }
    fn atomic_fence(&mut self, order: AtomicOrdering, scope: SynchronizationScope) {
        // Weaker fences only restrict the compiler, which here never reorders memory accesses.
        if matches!((order, scope), (AtomicOrdering::SeqCst, SynchronizationScope::CrossThread)) {
            self.effect(Op::Fence);
        }
    }
    fn set_invariant_load(&mut self, _: Value) {}
    fn lifetime_start(&mut self, _: Value, _: Size) {}
    fn lifetime_end(&mut self, _: Value, _: Size) {}

    fn call(
        &mut self,
        ty: SigId,
        _: Option<&CodegenFnAttrs>,
        abi: Option<&FnAbi<'tcx, Ty<'tcx>>>,
        f: Value,
        slot: ReturnSlot<Value>,
        args: &[Value],
        _: Option<&()>,
        _: Option<Instance<'tcx>>,
    ) -> Value {
        let sig = match abi {
            Some(abi) => Rc::new(FnSig::of_abi(abi)),
            None => self.cx.sig(ty),
        };
        let mut all = vec![];
        if let ReturnSlot::Indirect(p) = slot {
            all.push(p);
        }
        all.extend_from_slice(args);
        self.call_sig(&sig, f, &all)
    }
    fn tail_call(
        &mut self,
        _: SigId,
        _: Option<&CodegenFnAttrs>,
        _: &FnAbi<'tcx, Ty<'tcx>>,
        _: Value,
        _: ReturnSlot<Value>,
        _: &[Value],
        _: Option<&()>,
        _: Option<Instance<'tcx>>,
    ) {
        self.trap("a guaranteed tail call", Type::Void);
        self.unreachable();
    }
    fn apply_attrs_to_cleanup_callsite(&mut self, _: Value) {}

    fn new_phi(&mut self) -> PhiBuilder {
        PhiBuilder { inputs: vec![] }
    }
    fn phi_output(&mut self, phi: PhiBuilder) -> Value {
        let ty = phi.inputs[0].1.ty();
        let at = self.at;
        // Phis come first in their block.
        let join = |part: &dyn Fn(Value) -> ir::Value| {
            let inputs: Vec<_> = phi.inputs.iter().map(|&(b, v)| (b, part(v))).collect();
            self.func(|f| {
                let ty = f.ty(inputs[0].1);
                let v = ir::Value(f.insts.len() as u32);
                f.insts.push(ir::Inst { op: Op::Phi(inputs), ty: Some(ty) });
                let n = f.blocks[at.idx()].iter().take_while(|v| matches!(f.insts[v.idx()].op, Op::Phi(_))).count();
                f.blocks[at.idx()].insert(n, v);
                v
            })
        };
        match phi.inputs[0].1 {
            Value::Undef(_) => Value::Undef(ty),
            Value::One(s, _) => Value::One(
                s,
                join(&|v| match v {
                    Value::One(_, x) => x,
                    v => bug!("phi input {v:?}"),
                }),
            ),
            Value::Two(..) => {
                let part = |v, k| match v {
                    Value::Two(_, a, b) => [a, b][k],
                    v => bug!("phi input {v:?}"),
                };
                Value::Two(ty, join(&|v| part(v, 0)), join(&|v| part(v, 1)))
            }
            _ => {
                let p = join(&|v| match v {
                    Value::Mem(_, p) => p,
                    v => bug!("phi input {v:?}"),
                });
                // The inputs' temporaries may be written again before this value is used.
                self.load_at(ty, p)
            }
        }
    }
}
