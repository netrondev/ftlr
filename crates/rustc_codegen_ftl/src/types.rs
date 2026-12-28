//! Backend types and values, and how function signatures map to `ftl-ir`.

use ftl_ir::{self as ir, Param, Sym, Ty};
use rustc_abi::{BackendRepr, Float, Integer, Primitive, Reg, RegKind, Scalar};
use rustc_middle::ty::layout::TyAndLayout;
use rustc_span::bug;
use rustc_target::callconv::{ArgAttributes, ArgExtension, CastTarget, FnAbi, IndirectMode, PassMode};

#[derive(Copy, Clone, PartialEq, Eq, Debug, Hash)]
pub enum Sc {
    /// 0 or 1 in an `i8`.
    Bool,
    /// Width in bits. Widths other than 8 to 64 by powers of two come only from the ABI, for
    /// aggregates of odd sizes; 128 is a pair of words.
    Int(u16),
    Ptr,
    F16,
    F32,
    F64,
    F128,
}

impl Sc {
    pub fn bits(self) -> u32 {
        match self {
            Sc::Bool => 1,
            Sc::Int(n) => n as u32,
            Sc::Ptr | Sc::F64 => 64,
            Sc::F16 => 16,
            Sc::F32 => 32,
            Sc::F128 => 128,
        }
    }
    pub fn size(self) -> u64 {
        self.bits().div_ceil(8) as u64
    }
    pub fn is_wide(self) -> bool {
        self.bits() > 64
    }
    pub fn is_float(self) -> bool {
        matches!(self, Sc::F16 | Sc::F32 | Sc::F64 | Sc::F128)
    }
    /// The register type; for a wide type, that of each half.
    pub fn ir(self) -> Ty {
        match self {
            Sc::F32 => Ty::F32,
            Sc::F64 => Ty::F64,
            _ => match self.bits() {
                0..=8 => Ty::I8,
                9..=16 => Ty::I16,
                17..=32 => Ty::I32,
                _ => Ty::I64,
            },
        }
    }
    pub fn mask(self) -> u128 {
        if self.bits() == 128 { u128::MAX } else { (1 << self.bits()) - 1 }
    }
    pub fn of(s: Scalar) -> Sc {
        match s.primitive() {
            _ if s.is_bool() => Sc::Bool,
            p => Sc::of_primitive(p),
        }
    }
    pub fn of_primitive(p: Primitive) -> Sc {
        match p {
            Primitive::Bool => Sc::Int(8),
            Primitive::Int(i, _) => Sc::of_integer(i),
            Primitive::Pointer(_) => Sc::Ptr,
            Primitive::Float(Float::F16 | Float::F16B) => Sc::F16,
            Primitive::Float(Float::F32) => Sc::F32,
            Primitive::Float(Float::F64) => Sc::F64,
            Primitive::Float(_) => Sc::F128,
        }
    }
    pub fn of_integer(i: Integer) -> Sc {
        Sc::Int(i.size().bits() as u16)
    }
    /// The type as it is in memory, where a `bool` is a byte.
    pub fn in_memory(self) -> Sc {
        if self == Sc::Bool { Sc::Int(8) } else { self }
    }
}

#[derive(Copy, Clone, PartialEq, Eq, Debug, Hash)]
pub enum Type {
    Void,
    S(Sc),
    Pair(Sc, Sc),
    Vec(Sc, u32),
    /// Bytes that only ever move through memory.
    Mem(u64),
}

impl Type {
    pub const PTR: Type = Type::S(Sc::Ptr);
    pub fn size(self) -> u64 {
        match self {
            Type::Void => 0,
            Type::S(s) => s.size(),
            Type::Pair(a, b) => Type::pair_offset(a, b) + b.size(),
            Type::Vec(e, n) => e.size() * n as u64,
            Type::Mem(n) => n,
        }
    }
    pub fn pair_offset(a: Sc, b: Sc) -> u64 {
        a.size().next_multiple_of(b.size().next_power_of_two())
    }
    pub fn sc(self) -> Sc {
        match self {
            Type::S(s) => s,
            _ => bug!("not a scalar: {self:?}"),
        }
    }
    pub fn of_reg(r: &Reg) -> Type {
        match (r.kind, r.size.bytes()) {
            (RegKind::Integer, n @ 1..=16) => Type::S(Sc::Int(n as u16 * 8)),
            (RegKind::Float, 4) => Type::S(Sc::F32),
            (RegKind::Float, 8) => Type::S(Sc::F64),
            (RegKind::Vector { .. }, n) => Type::Vec(Sc::Int(8), n as u32),
            _ => bug!("unsupported register class {r:?}"),
        }
    }
    pub fn of_cast(c: &CastTarget) -> Type {
        let mut regs: Vec<Type> = c.prefix.iter().map(Type::of_reg).collect();
        let (unit, mut left) = (c.rest.unit, c.rest.total);
        while left.bytes() > 0 {
            regs.push(Type::of_reg(&Reg { kind: unit.kind, size: unit.size.min(left) }));
            left = left - unit.size.min(left);
        }
        match regs[..] {
            [t] => t,
            [Type::S(a), Type::S(b)] => Type::Pair(a, b),
            _ => bug!("unsupported argument registers {c:?}"),
        }
    }
    /// The type of a loaded value; a `bool` is `Sc::Bool`.
    pub fn immediate(l: TyAndLayout<'_>) -> Type {
        match l.backend_repr {
            BackendRepr::Scalar(s) => Type::S(Sc::of(s)),
            BackendRepr::ScalarPair { a, b, .. } => Type::Pair(Sc::of(a), Sc::of(b)),
            BackendRepr::SimdVector { element, count } => Type::Vec(Sc::of_primitive(element.primitive()), count.as_u64() as u32),
            _ => Type::Mem(l.size.bytes()),
        }
    }
    pub fn in_memory(l: TyAndLayout<'_>) -> Type {
        match Type::immediate(l) {
            Type::S(s) => Type::S(s.in_memory()),
            t => t,
        }
    }
}

/// Constants stay symbolic until an instruction uses them.
#[derive(Copy, Clone, PartialEq, Eq, Debug)]
pub enum Value {
    Undef(Type),
    /// Integer value or float bit pattern, truncated to the type.
    Const(Sc, u128),
    /// Address of a symbol plus an offset.
    Sym(Sc, Sym, i64),
    One(Sc, ir::Value),
    /// A wide scalar, low half first, or a pair.
    Two(Type, ir::Value, ir::Value),
    /// Address of a temporary that nothing writes to after this value was made.
    Mem(Type, ir::Value),
    /// A constant vector; the index is into `CodegenCx::lanes`.
    Lanes(Type, u32),
}

impl Value {
    pub fn ty(self) -> Type {
        match self {
            Value::Const(s, _) | Value::Sym(s, ..) | Value::One(s, _) => Type::S(s),
            Value::Undef(t) | Value::Two(t, ..) | Value::Mem(t, _) | Value::Lanes(t, _) => t,
        }
    }
    pub fn int(s: Sc, v: u128) -> Value {
        Value::Const(s, v & s.mask())
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct Arg {
    pub ty: Type,
    /// Size and alignment, when the bytes go on the stack.
    pub byval: Option<(u32, u32)>,
    /// The caller sign-extends it to 32 bits.
    pub sext: bool,
}

/// A signature as `rustc_codegen_ssa` counts arguments.
#[derive(Clone, PartialEq, Debug)]
pub struct FnSig {
    pub args: Vec<Arg>,
    pub ret: Type,
    /// The first argument is the address for the result, which is also returned.
    pub indirect_ret: bool,
    /// A small result is sign-extended to 32 bits.
    pub ret_sext: bool,
}

/// How a vector of some size travels in a register.
pub fn vector_reg(bytes: u64) -> Option<Ty> {
    match bytes {
        1..=4 => Some(Ty::F32),
        5..=8 => Some(Ty::F64),
        9..=16 => Some(Ty::V128),
        _ => None,
    }
}

impl FnSig {
    pub fn simple(args: &[Type], ret: Type) -> FnSig {
        let args = args.iter().map(|&ty| Arg { ty, byval: None, sext: false }).collect();
        FnSig { args, ret, indirect_ret: false, ret_sext: false }
    }

    pub fn of_abi<'tcx>(abi: &FnAbi<'tcx, rustc_middle::ty::Ty<'tcx>>) -> FnSig {
        let mut args = vec![];
        let plain = |ty| Arg { ty, byval: None, sext: false };
        let scalar = |s: Sc, a: &ArgAttributes| Arg {
            ty: Type::S(s),
            byval: None,
            sext: matches!(a.arg_ext, Some(ArgExtension { signedness: rustc_abi::Signedness::Signed, .. })) && s.bits() < 32,
        };
        let ret_sext = matches!(&abi.ret.mode, PassMode::Direct(a)
            if matches!(a.arg_ext, Some(ArgExtension { signedness: rustc_abi::Signedness::Signed, .. })));
        let indirect_ret = matches!(abi.ret.mode, PassMode::Indirect { .. });
        let ret = match &abi.ret.mode {
            PassMode::Ignore => Type::Void,
            PassMode::Direct(_) | PassMode::Pair(..) => Type::immediate(abi.ret.layout),
            PassMode::Cast { cast, .. } => Type::of_cast(cast),
            PassMode::Indirect { .. } => {
                args.push(plain(Type::PTR));
                Type::Void
            }
            PassMode::IndirectUnsized { .. } => bug!("unsized return value"),
        };
        for a in abi.args.iter() {
            match &a.mode {
                PassMode::Ignore => {}
                PassMode::Direct(attrs) => match Type::immediate(a.layout) {
                    Type::S(s) => args.push(scalar(s, attrs)),
                    t => args.push(plain(t)),
                },
                PassMode::Pair(x, y) => {
                    let Type::Pair(s, t) = Type::immediate(a.layout) else { bug!("pair argument {a:?}") };
                    args.push(scalar(s, x));
                    args.push(scalar(t, y));
                }
                PassMode::Cast { cast, .. } => args.push(plain(Type::of_cast(cast))),
                PassMode::Indirect { mode: IndirectMode::OnStack, .. } => {
                    let align = a.layout.align.bytes().max(8) as u32;
                    let byval = Some((a.layout.size.bytes().next_multiple_of(8) as u32, align));
                    args.push(Arg { ty: Type::PTR, byval, sext: false });
                }
                PassMode::Indirect { .. } => args.push(plain(Type::PTR)),
                PassMode::IndirectUnsized { .. } => args.extend([plain(Type::PTR), plain(Type::PTR)]),
            }
        }
        FnSig { args, ret, indirect_ret, ret_sext }
    }

    pub fn ir(&self) -> ir::Sig {
        ir::Sig { params: self.args.iter().flat_map(Arg::params).collect(), rets: self.ret_tys() }
    }
    /// `f16` and `f128` have their own calling convention, which is not implemented.
    pub fn has_odd_floats(&self) -> bool {
        let odd = |t| match t {
            Type::S(s) => matches!(s, Sc::F16 | Sc::F128),
            Type::Pair(a, b) => [a, b].iter().any(|s| matches!(s, Sc::F16 | Sc::F128)),
            _ => false,
        };
        odd(self.ret) || self.args.iter().any(|a| odd(a.ty))
    }

    pub fn ret_tys(&self) -> Vec<Ty> {
        match self.ret {
            _ if self.indirect_ret => vec![Ty::PTR],
            Type::Void => vec![],
            Type::S(s) if s.is_wide() => vec![Ty::I64; 2],
            // Callers may expect small integers extended to 32 bits.
            Type::S(s) if !s.is_float() && s.bits() < 32 => vec![Ty::I32],
            Type::S(s) => vec![s.ir()],
            Type::Pair(a, b) => vec![a.ir(), b.ir()],
            Type::Vec(..) | Type::Mem(_) => match vector_reg(self.ret.size()) {
                Some(t) => vec![t],
                None => bug!("unsupported return type {:?}", self.ret),
            },
        }
    }
}

impl Arg {
    pub fn params(&self) -> Vec<Param> {
        match (self.byval, self.ty) {
            (Some((size, align)), _) => vec![Param::ByVal { size, align }],
            (_, Type::S(s)) if s.is_wide() => vec![Param::Lo128, Param::Hi128],
            (_, Type::S(_)) if self.sext => vec![Param::Val(Ty::I32)],
            (_, Type::S(s)) => vec![Param::Val(s.ir())],
            (_, Type::Pair(a, b)) => vec![Param::Val(a.ir()), Param::Val(b.ir())],
            (_, t) => match vector_reg(t.size()) {
                Some(r) => vec![Param::Val(r)],
                None => bug!("unsupported argument type {t:?}"),
            },
        }
    }
}

pub fn signed(t: rustc_middle::ty::Ty<'_>) -> bool {
    matches!(t.kind(), rustc_middle::ty::Int(_))
}
