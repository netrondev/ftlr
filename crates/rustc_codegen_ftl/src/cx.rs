//! Per-codegen-unit state: symbols, constants and statics.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use ftl_ir::{self as ir, Data, DataReloc, Def, Sym};
use rustc_abi::{self as abi, AddressSpace, Float, HasDataLayout, Reg, Size, TargetDataLayout};
use rustc_ast::InlineAsmTemplatePiece;
use rustc_attr_ir::{InlineAttr, Linkage};
use rustc_codegen_ssa::diagnostics as ssa_errors;
use rustc_codegen_ssa::traits::*;
use rustc_data_structures::fx::{FxHashMap, FxHashSet};
use rustc_hir::def_id::DefId;
use rustc_middle::middle::codegen_fn_attrs::CodegenFnAttrFlags;
use rustc_middle::mir::interpret::{ConstAllocation, GlobalAlloc, Scalar};
use rustc_middle::mono::{CodegenUnit, Visibility};
use rustc_middle::ty::layout::{FnAbiError, FnAbiOf, FnAbiOfHelpers, FnAbiRequest, HasTyCtxt, HasTypingEnv, LayoutError, LayoutOfHelpers, TyAndLayout};
use rustc_middle::ty::{self, ExistentialTraitRef, Instance, Intrinsic, Ty, TyCtxt};
use rustc_session::{PointerAuthSchema, Session};
use rustc_span::{Span, Symbol};
use rustc_target::callconv::{CastTarget, FnAbi};
use rustc_target::spec::{HasTargetSpec, HasX86AbiOpt, Target, X86Abi};

use crate::types::{FnSig, Sc, Type, Value};

pub struct CodegenCx<'tcx> {
    pub tcx: TyCtxt<'tcx>,
    #[allow(dead_code)]
    cgu: &'tcx CodegenUnit<'tcx>,
    pub m: RefCell<ir::Module>,
    names: RefCell<FxHashMap<String, Sym>>,
    fns: RefCell<FxHashMap<Instance<'tcx>, Sym>>,
    statics: RefCell<FxHashMap<DefId, Sym>>,
    /// By the address of the interned allocation.
    allocs: RefCell<FxHashMap<usize, Sym>>,
    sigs: RefCell<Vec<Rc<FnSig>>>,
    pub fn_sigs: RefCell<FxHashMap<Sym, Rc<FnSig>>>,
    /// Incoming arguments of the functions being built.
    pub params: RefCell<FxHashMap<Sym, Rc<Vec<Value>>>>,
    pub lanes: RefCell<Vec<Rc<Vec<Value>>>>,
    /// Temporaries that hold the same constant in every lane.
    pub splats: RefCell<FxHashMap<(Sym, ir::Value), u128>>,
    vtables: RefCell<FxHashMap<(Ty<'tcx>, Option<ExistentialTraitRef<'tcx>>), Value>>,
    /// Functions marked `#[inline]` and the like.
    inline: RefCell<FxHashMap<Sym, ir::Inline>>,
    /// Target features that functions enable for themselves.
    pub features: RefCell<FxHashMap<Sym, Vec<Symbol>>>,
    anon: Cell<u32>,
    warned: RefCell<FxHashSet<String>>,
}

/// An index into `CodegenCx::sigs`: signatures have to be `Copy`.
#[derive(Copy, Clone, PartialEq, Debug)]
pub struct SigId(u32);

pub struct PhiBuilder {
    pub inputs: Vec<(ir::Block, Value)>,
}

impl<'tcx> CodegenCx<'tcx> {
    pub fn new(tcx: TyCtxt<'tcx>, cgu: &'tcx CodegenUnit<'tcx>) -> Self {
        CodegenCx {
            tcx,
            cgu,
            m: Default::default(),
            names: Default::default(),
            fns: Default::default(),
            statics: Default::default(),
            allocs: Default::default(),
            sigs: Default::default(),
            fn_sigs: Default::default(),
            params: Default::default(),
            lanes: Default::default(),
            splats: Default::default(),
            vtables: Default::default(),
            inline: Default::default(),
            features: Default::default(),
            anon: Cell::new(0),
            warned: Default::default(),
        }
    }

    pub fn finish(self) -> ir::Module {
        let mut m = self.m.into_inner();
        let check = cfg!(debug_assertions) || std::env::var_os("FTL_VERIFY").is_some();
        let inline = self.inline.into_inner();
        for (k, s) in m.syms.iter_mut().enumerate() {
            if let Def::Func(f) = &mut s.def {
                f.inline = inline.get(&Sym(k as u32)).copied().unwrap_or_default();
                f.prune();
                if check && let Err(e) = ir::verify(f) {
                    panic!("invalid IR for {}: {e}\n{f}", s.name);
                }
            }
        }
        m
    }

    /// Reports something the backend cannot compile. The caller emits a trap in its place, so
    /// that a program is never silently wrong.
    pub fn unsupported(&self, what: &str, span: Span) {
        if self.warned.borrow_mut().insert(what.to_string()) {
            self.tcx.dcx().span_warn(span, format!("ftl: {what} is not supported; it will trap when reached"));
        }
    }

    pub fn sig(&self, s: SigId) -> Rc<FnSig> {
        self.sigs.borrow()[s.0 as usize].clone()
    }
    fn intern_sig(&self, s: FnSig) -> SigId {
        let mut sigs = self.sigs.borrow_mut();
        sigs.push(Rc::new(s));
        SigId(sigs.len() as u32 - 1)
    }

    /// The symbol of that name, declared as an import if it is new.
    pub fn symbol(&self, name: &str, linkage: ir::Linkage) -> Sym {
        if let Some(&s) = self.names.borrow().get(name) {
            return s;
        }
        let s = self.m.borrow_mut().declare(name, linkage);
        self.names.borrow_mut().insert(name.to_string(), s);
        s
    }
    fn define_symbol(&self, name: &str, linkage: Linkage, vis: Visibility) -> Sym {
        let l = match (linkage, vis) {
            (Linkage::Internal | Linkage::AvailableExternally, _) => ir::Linkage::Local,
            (Linkage::External, Visibility::Default | Visibility::Protected) => ir::Linkage::Export,
            (Linkage::External, Visibility::Hidden) => ir::Linkage::Hidden,
            _ => ir::Linkage::Weak,
        };
        let s = self.symbol(name, l);
        self.m.borrow_mut().syms[s.idx()].linkage = l;
        s
    }
    fn anon_symbol(&self) -> Sym {
        let n = self.anon.get();
        self.anon.set(n + 1);
        self.m.borrow_mut().declare(format!(".Lftl.{n}"), ir::Linkage::Local)
    }

    fn alloc_data(&self, alloc: ConstAllocation<'_>) -> Data {
        let a = alloc.inner();
        let mut bytes = a.inspect_with_uninit_and_ptr_outside_interpreter(0..a.len()).to_vec();
        let mut relocs = vec![];
        for &(at, prov) in a.provenance().ptrs().iter() {
            let at = at.bytes();
            let word = &mut bytes[at as usize..at as usize + 8];
            let addend = i64::from_le_bytes(word.try_into().unwrap());
            match self.global_address(self.tcx.global_alloc(prov.alloc_id())) {
                Ok(sym) => {
                    word.fill(0);
                    relocs.push(DataReloc { at, sym, addend });
                }
                Err(base) => word.copy_from_slice(&addend.wrapping_add(base as i64).to_le_bytes()),
            }
        }
        Data { bytes, align: a.align.bytes() as u32, writable: a.mutability.is_mut(), tls: false, relocs }
    }

    /// The symbol of an allocation, or a plain address if it needs none.
    fn global_address(&self, g: GlobalAlloc<'tcx>) -> Result<Sym, u64> {
        let alloc = match g {
            GlobalAlloc::Function { instance, .. } => return Ok(self.get_fn(instance)),
            GlobalAlloc::Static(d) => return Ok(self.static_symbol(d)),
            // The offset holds the bytes of the hash.
            GlobalAlloc::TypeId { .. } => return Err(0),
            GlobalAlloc::Memory(a) if a.inner().len() == 0 => return Err(a.inner().align.bytes()),
            GlobalAlloc::Memory(a) => a,
            GlobalAlloc::VTable(ty, dyn_ty) => {
                let principal = dyn_ty.principal().map(|p| self.tcx.instantiate_bound_regions_with_erased(p));
                self.tcx.global_alloc(self.tcx.vtable_allocation((ty, principal))).unwrap_memory()
            }
        };
        Ok(self.alloc_symbol(alloc))
    }

    fn alloc_symbol(&self, alloc: ConstAllocation<'_>) -> Sym {
        let key = alloc.inner() as *const _ as usize;
        if let Some(&s) = self.allocs.borrow().get(&key) {
            return s;
        }
        let s = self.anon_symbol();
        self.allocs.borrow_mut().insert(key, s);
        let d = self.alloc_data(alloc);
        self.m.borrow_mut().define(s, Def::Data(Box::new(d)));
        s
    }

    /// Read-only data holding a vector whose lanes are all constants.
    pub fn constant_lanes(&self, id: u32) -> Option<Sym> {
        let lanes = self.lanes.borrow()[id as usize].clone();
        let mut bytes = vec![];
        for v in lanes.iter() {
            let &Value::Const(s, k) = v else { return None };
            bytes.extend_from_slice(&k.to_le_bytes()[..s.in_memory().size() as usize]);
        }
        let s = self.anon_symbol();
        let data = Data { bytes, align: 16, writable: false, tls: false, relocs: vec![] };
        self.m.borrow_mut().define(s, Def::Data(Box::new(data)));
        Some(s)
    }

    pub fn is_thread_local(&self, d: DefId) -> bool {
        self.tcx.codegen_fn_attrs(d).flags.contains(CodegenFnAttrFlags::THREAD_LOCAL)
    }

    pub fn static_symbol(&self, d: DefId) -> Sym {
        if let Some(&s) = self.statics.borrow().get(&d) {
            return s;
        }
        let name = self.tcx.symbol_name(Instance::mono(self.tcx, d)).name;
        let s = match self.tcx.codegen_fn_attrs(d).import_linkage {
            // The static holds the address of the symbol, null if that is weak and undefined.
            Some(l) => {
                let weak = l == Linkage::ExternalWeak;
                let target = self.symbol(name, if weak { ir::Linkage::ImportWeak } else { ir::Linkage::Import });
                let s = self.anon_symbol();
                let relocs = vec![DataReloc { at: 0, sym: target, addend: 0 }];
                let data = Data { bytes: vec![0; 8], align: 8, writable: false, tls: false, relocs };
                self.m.borrow_mut().define(s, Def::Data(Box::new(data)));
                s
            }
            None => self.symbol(name, ir::Linkage::Import),
        };
        self.statics.borrow_mut().insert(d, s);
        s
    }
}

impl<'tcx> BackendTypes for CodegenCx<'tcx> {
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

impl<'tcx> HasTyCtxt<'tcx> for CodegenCx<'tcx> {
    fn tcx(&self) -> TyCtxt<'tcx> {
        self.tcx
    }
}
impl HasDataLayout for CodegenCx<'_> {
    fn data_layout(&self) -> &TargetDataLayout {
        &self.tcx.data_layout
    }
}
impl HasTargetSpec for CodegenCx<'_> {
    fn target_spec(&self) -> &Target {
        &self.tcx.sess.target
    }
}
impl HasX86AbiOpt for CodegenCx<'_> {
    fn x86_abi_opt(&self) -> X86Abi {
        self.tcx.x86_abi_opt()
    }
}
impl<'tcx> HasTypingEnv<'tcx> for CodegenCx<'tcx> {
    fn typing_env(&self) -> ty::TypingEnv<'tcx> {
        ty::TypingEnv::fully_monomorphized()
    }
}
impl<'tcx> LayoutOfHelpers<'tcx> for CodegenCx<'tcx> {
    fn handle_layout_err(&self, err: LayoutError<'tcx>, span: Span, ty: Ty<'tcx>) -> ! {
        match err {
            LayoutError::SizeOverflow(_) | LayoutError::InvalidSimd { .. } | LayoutError::ReferencesError(_) => {
                self.tcx.dcx().span_fatal(span, err.to_string())
            }
            _ => self.tcx.dcx().emit_fatal(ssa_errors::FailedToGetLayout { span, ty, err }),
        }
    }
}
impl<'tcx> FnAbiOfHelpers<'tcx> for CodegenCx<'tcx> {
    fn handle_fn_abi_err(&self, err: FnAbiError<'tcx>, span: Span, req: FnAbiRequest<'tcx>) -> ! {
        self.tcx.dcx().span_fatal(span, format!("cannot compute a call ABI: {err:?} for {req:?}"))
    }
}

impl BaseTypeCodegenMethods for CodegenCx<'_> {
    fn type_i8(&self) -> Type {
        Type::S(Sc::Int(8))
    }
    fn type_i16(&self) -> Type {
        Type::S(Sc::Int(16))
    }
    fn type_i32(&self) -> Type {
        Type::S(Sc::Int(32))
    }
    fn type_i64(&self) -> Type {
        Type::S(Sc::Int(64))
    }
    fn type_i128(&self) -> Type {
        Type::S(Sc::Int(128))
    }
    fn type_isize(&self) -> Type {
        Type::S(Sc::Int(64))
    }
    fn type_f16(&self) -> Type {
        Type::S(Sc::F16)
    }
    fn type_f16b(&self) -> Type {
        Type::S(Sc::F16)
    }
    fn type_f32(&self) -> Type {
        Type::S(Sc::F32)
    }
    fn type_f64(&self) -> Type {
        Type::S(Sc::F64)
    }
    fn type_f128(&self) -> Type {
        Type::S(Sc::F128)
    }
    fn type_ppcf128(&self) -> Type {
        Type::S(Sc::F128)
    }
    fn type_x87_f80(&self) -> Type {
        Type::S(Sc::F128)
    }
    fn type_func(&self, args: &[Type], ret: Type) -> SigId {
        self.intern_sig(FnSig::simple(args, ret))
    }
    fn type_ptr(&self) -> Type {
        Type::PTR
    }
    fn type_ptr_ext(&self, _: AddressSpace) -> Type {
        Type::PTR
    }
    fn vector_element_type_and_length(&self, ty: Type) -> Option<(Type, u64)> {
        match ty {
            Type::Vec(e, n) => Some((Type::S(e), n as u64)),
            _ => None,
        }
    }
    fn float_type(&self, ty: Type) -> Option<Float> {
        match ty {
            Type::S(Sc::F16) => Some(Float::F16),
            Type::S(Sc::F32) => Some(Float::F32),
            Type::S(Sc::F64) => Some(Float::F64),
            Type::S(Sc::F128) => Some(Float::F128),
            _ => None,
        }
    }
    fn int_width(&self, ty: Type) -> Option<u64> {
        match ty {
            Type::S(s @ (Sc::Bool | Sc::Int(_))) => Some(s.bits() as u64),
            _ => None,
        }
    }
    fn val_ty(&self, v: Value) -> Type {
        v.ty()
    }
}

impl<'tcx> LayoutTypeCodegenMethods<'tcx> for CodegenCx<'tcx> {
    fn backend_type(&self, l: TyAndLayout<'tcx>) -> Type {
        Type::in_memory(l)
    }
    fn cast_backend_type(&self, c: &CastTarget) -> Type {
        Type::of_cast(c)
    }
    fn fn_decl_backend_type(&self, abi: &FnAbi<'tcx, Ty<'tcx>>) -> SigId {
        self.intern_sig(FnSig::of_abi(abi))
    }
    fn fn_ptr_backend_type(&self, _: &FnAbi<'tcx, Ty<'tcx>>) -> Type {
        Type::PTR
    }
    fn reg_backend_type(&self, r: &Reg) -> Type {
        Type::of_reg(r)
    }
    fn immediate_backend_type(&self, l: TyAndLayout<'tcx>) -> Type {
        Type::immediate(l)
    }
    fn scalar_pair_element_backend_type(&self, l: TyAndLayout<'tcx>, index: usize, immediate: bool) -> Type {
        let Type::Pair(a, b) = Type::immediate(l) else { rustc_span::bug!("not a scalar pair: {l:?}") };
        let s = [a, b][index];
        Type::S(if immediate { s } else { s.in_memory() })
    }
}
impl<'tcx> TypeMembershipCodegenMethods<'tcx> for CodegenCx<'tcx> {}

impl ConstCodegenMethods for CodegenCx<'_> {
    fn const_null(&self, t: Type) -> Value {
        match t {
            Type::S(s) => Value::Const(s, 0),
            t => Value::Undef(t),
        }
    }
    fn const_undef(&self, t: Type) -> Value {
        Value::Undef(t)
    }
    fn const_poison(&self, t: Type) -> Value {
        Value::Undef(t)
    }
    fn const_bool(&self, v: bool) -> Value {
        Value::Const(Sc::Bool, v as u128)
    }
    fn const_i8(&self, i: i8) -> Value {
        Value::int(Sc::Int(8), i as u128)
    }
    fn const_i16(&self, i: i16) -> Value {
        Value::int(Sc::Int(16), i as u128)
    }
    fn const_i32(&self, i: i32) -> Value {
        Value::int(Sc::Int(32), i as u128)
    }
    fn const_i64(&self, i: i64) -> Value {
        Value::int(Sc::Int(64), i as u128)
    }
    fn const_int(&self, t: Type, i: i64) -> Value {
        Value::int(t.sc(), i as u128)
    }
    fn const_u8(&self, i: u8) -> Value {
        Value::Const(Sc::Int(8), i as u128)
    }
    fn const_u32(&self, i: u32) -> Value {
        Value::Const(Sc::Int(32), i as u128)
    }
    fn const_u64(&self, i: u64) -> Value {
        Value::Const(Sc::Int(64), i as u128)
    }
    fn const_u128(&self, i: u128) -> Value {
        Value::Const(Sc::Int(128), i)
    }
    fn const_usize(&self, i: u64) -> Value {
        Value::Const(Sc::Int(64), i as u128)
    }
    fn const_uint(&self, t: Type, i: u64) -> Value {
        Value::int(t.sc(), i as u128)
    }
    fn const_uint_big(&self, t: Type, u: u128) -> Value {
        Value::int(t.sc(), u)
    }
    fn const_real(&self, t: Type, v: f64) -> Value {
        match t.sc() {
            Sc::F32 => Value::Const(Sc::F32, (v as f32).to_bits() as u128),
            Sc::F64 => Value::Const(Sc::F64, v.to_bits() as u128),
            s => rustc_span::bug!("float constant of type {s:?}"),
        }
    }
    fn const_str(&self, s: &str) -> (Value, Value) {
        let sym = self.anon_symbol();
        let data = Data { bytes: s.as_bytes().to_vec(), align: 1, writable: false, tls: false, relocs: vec![] };
        self.m.borrow_mut().define(sym, Def::Data(Box::new(data)));
        (Value::Sym(Sc::Ptr, sym, 0), self.const_usize(s.len() as u64))
    }
    fn const_vector(&self, v: &[Value]) -> Value {
        let mut lanes = self.lanes.borrow_mut();
        lanes.push(Rc::new(v.to_vec()));
        Value::Lanes(Type::Vec(v[0].ty().sc(), v.len() as u32), lanes.len() as u32 - 1)
    }
    fn const_to_opt_uint(&self, v: Value) -> Option<u64> {
        self.const_to_opt_u128(v, false).and_then(|v| v.try_into().ok())
    }
    fn const_to_opt_u128(&self, v: Value, sign_ext: bool) -> Option<u128> {
        let Value::Const(s, k) = v else { return None };
        let up = 128 - s.bits();
        Some(if sign_ext { ((k << up) as i128 >> up) as u128 } else { k })
    }
    fn scalar_to_backend_with_pac(&self, cv: Scalar, l: abi::Scalar, ty: Type, _: Option<&PointerAuthSchema>) -> Value {
        let sc = ty.sc();
        match cv {
            Scalar::Int(i) => Value::int(sc, i.to_bits(l.size(self))),
            Scalar::Ptr(p, _) => {
                let (prov, offset) = p.prov_and_relative_offset();
                match self.global_address(self.tcx.global_alloc(prov.alloc_id())) {
                    Ok(s) => Value::Sym(sc, s, offset.bytes() as i64),
                    Err(base) => Value::int(sc, base.wrapping_add(offset.bytes()) as u128),
                }
            }
        }
    }
    fn const_ptr_byte_offset_inbounds(&self, v: Value, offset: Size) -> Value {
        match v {
            Value::Sym(t, s, at) => Value::Sym(t, s, at + offset.bytes() as i64),
            Value::Const(t, k) => Value::int(t, k + offset.bytes() as u128),
            v => rustc_span::bug!("not a constant address: {v:?}"),
        }
    }
}

impl StaticCodegenMethods for CodegenCx<'_> {
    fn static_addr_of(&self, alloc: ConstAllocation<'_>, _: Option<&str>) -> Value {
        Value::Sym(Sc::Ptr, self.alloc_symbol(alloc), 0)
    }
    fn codegen_static(&mut self, d: DefId) {
        let Ok(alloc) = self.tcx.eval_static_initializer(d) else { return };
        let mut data = self.alloc_data(alloc);
        let attrs = self.tcx.codegen_fn_attrs(d);
        data.tls = self.is_thread_local(d);
        let s = self.static_symbol(d);
        let mut m = self.m.borrow_mut();
        m.syms[s.idx()].section = attrs.link_section.map(|s| s.to_string());
        m.define(s, Def::Data(Box::new(data)));
    }
    fn codegen_const(&mut self, _: DefId) {}
}

impl<'tcx> MiscCodegenMethods<'tcx> for CodegenCx<'tcx> {
    fn vtables(&self) -> &RefCell<FxHashMap<(Ty<'tcx>, Option<ExistentialTraitRef<'tcx>>), Value>> {
        &self.vtables
    }
    fn get_fn(&self, instance: Instance<'tcx>) -> Sym {
        if let Some(&s) = self.fns.borrow().get(&instance) {
            return s;
        }
        let s = self.symbol(self.tcx.symbol_name(instance).name, ir::Linkage::Import);
        self.fns.borrow_mut().insert(instance, s);
        s
    }
    fn get_fn_addr(&self, instance: Instance<'tcx>, _: Option<&PointerAuthSchema>) -> Value {
        Value::Sym(Sc::Ptr, self.get_fn(instance), 0)
    }
    fn eh_personality(&self) -> Sym {
        self.symbol("rust_eh_personality", ir::Linkage::Import)
    }
    fn sess(&self) -> &Session {
        self.tcx.sess
    }
    fn set_frame_pointer_type(&self, _: Sym) {}
    fn apply_target_cpu_attr(&self, _: Sym) {}
    fn declare_c_main(&self, sig: SigId) -> Option<Sym> {
        let name = self.tcx.sess.target.entry_name.as_ref();
        if self.names.borrow().contains_key(name) {
            return None;
        }
        let s = self.symbol(name, ir::Linkage::Export);
        self.fn_sigs.borrow_mut().insert(s, self.sig(sig));
        Some(s)
    }
    fn intrinsic_call_expects_place_always(&self, name: Intrinsic) -> bool {
        matches!(name, Intrinsic::Rustc(n) if n.as_str() == "black_box")
    }
}

impl<'tcx> PreDefineCodegenMethods<'tcx> for CodegenCx<'tcx> {
    fn predefine_static(&mut self, d: DefId, linkage: Linkage, vis: Visibility, name: &str) {
        let s = self.define_symbol(name, linkage, vis);
        self.statics.borrow_mut().insert(d, s);
    }
    fn predefine_fn(&mut self, instance: Instance<'tcx>, linkage: Linkage, vis: Visibility, name: &str) {
        let s = self.define_symbol(name, linkage, vis);
        let sig = Rc::new(FnSig::of_abi(self.fn_abi_of_instance(instance, ty::List::empty())));
        let attrs = self.tcx.codegen_instance_attrs(instance.def);
        self.m.borrow_mut().syms[s.idx()].section = attrs.link_section.map(|s| s.to_string());
        if !attrs.target_features.is_empty() {
            let names = attrs.target_features.iter().map(|f| f.name).collect();
            self.features.borrow_mut().insert(s, names);
        }
        let inline = match attrs.inline {
            _ if attrs.flags.contains(CodegenFnAttrFlags::COLD) => ir::Inline::Never,
            InlineAttr::None => ir::Inline::Auto,
            InlineAttr::Hint => ir::Inline::Hint,
            InlineAttr::Never => ir::Inline::Never,
            _ => ir::Inline::Always,
        };
        self.inline.borrow_mut().insert(s, inline);
        self.fn_sigs.borrow_mut().insert(s, sig);
        self.fns.borrow_mut().insert(instance, s);
    }
}

impl<'tcx> DebugInfoCodegenMethods<'tcx> for CodegenCx<'tcx> {
    fn create_vtable_debuginfo(&self, _: Ty<'tcx>, _: Option<ExistentialTraitRef<'tcx>>, _: Value) {}
}

impl<'tcx> AsmCodegenMethods<'tcx> for CodegenCx<'tcx> {
    fn codegen_global_asm(
        &mut self,
        _: &[InlineAsmTemplatePiece],
        _: &[GlobalAsmOperandRef<'tcx>],
        _: rustc_ast::InlineAsmOptions,
        spans: &[Span],
        _: &[String],
    ) {
        let span = spans.first().copied().unwrap_or_default();
        self.tcx.dcx().span_err(span, "ftl: global and naked assembly are not supported");
    }
    fn mangled_name(&self, instance: Instance<'tcx>) -> String {
        self.tcx.symbol_name(instance).name.to_string()
    }
}
