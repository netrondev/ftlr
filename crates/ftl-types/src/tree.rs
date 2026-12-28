//! Bodies after checking: every step that the language leaves out is written down, and everything
//! has a type. This is what code is made from.

use std::borrow::Cow;
use std::rc::Rc;

use ftl_syntax::Kind as K;

use crate::ty::*;

/// Index into `Tree::exprs`.
pub type Id = u32;
/// Index into `Tree::pats`.
pub type Pid = u32;

pub struct Expr {
    pub e: E,
    pub ty: Ty,
}
pub struct Pat {
    pub p: P,
    /// The type of what is matched.
    pub ty: Ty,
}

#[derive(Clone, Debug)]
pub enum E {
    /// Something that is not supported yet.
    Missing(&'static str),
    /// `.await` of a future.
    Await(Id),
    /// Numbers, characters and `bool`.
    Int(Number),
    /// The digits, since rounding depends on the type.
    Float(Rc<str>),
    Str(Rc<[u8]>),
    Bytes(Rc<[u8]>),
    /// With the 0 at the end.
    CStr(Rc<[u8]>),
    Local(u32),
    /// A constant parameter, as an argument.
    Param(Ty),
    Const(u32, List),
    Static(u32),
    /// A function, or the constructor of a struct or variant: its type says which.
    Fn,
    /// A struct, union or variant, its fields, and what the others are taken from.
    Adt(u32, Box<[(u32, Id)]>, Option<Id>),
    Tuple(Box<[Id]>),
    Array(Box<[Id]>),
    Repeat(Id),
    Call(Id, Box<[Id]>),
    /// `f(..)` through `Fn`, `FnMut` or `FnOnce`: the trait.
    CallTrait(u32, Id, Box<[Id]>),
    Field(Id, u32),
    Index(Id, Id),
    /// `*Index::index(&a, b)`, or `index_mut` if it has to be changed.
    OverIndex(Id, Id),
    Deref(Id),
    /// `*Deref::deref(&a)`, or `deref_mut`.
    OverDeref(Id),
    Ref(bool, Id),
    Raw(bool, Id),
    Neg(Id),
    Not(Id),
    Bin(K, Id, Id),
    And(Id, Id),
    Or(Id, Id),
    Let(Pid, Id),
    Assign(Id, Id),
    AssignOp(K, Id, Id),
    Cast(Id),
    /// Any of the coercions that change what a value is, as its type says.
    Coerce(Id),
    /// An expression without a value as one of another type.
    Never(Id),
    Block(Box<[Stmt]>, Option<Id>),
    /// `const { .. }`, which is evaluated before the program runs.
    Ahead(Id),
    If(Id, Id, Option<Id>),
    Match(Id, Box<[(Pid, Option<Id>, Id)]>),
    Loop(u32, Id),
    While(u32, Id, Id),
    /// Pattern, the iterator, the type of `Iterator::next` for it, and the body.
    For(u32, Pid, Id, Ty, Id),
    /// A block that `break` leaves.
    Labeled(u32, Id),
    Break(u32, Option<Id>),
    Continue(u32),
    Return(Option<Id>),
    /// `a?`: the types of `Try::branch` and `FromResidual::from_residual`, and the `try` block around.
    Try(Id, Ty, Ty, Option<u32>),
    Closure(u32),
    /// The template, and each argument with how it is shown.
    Format(Box<Format>),
    /// The name of a built-in macro of `core`, for what is made in place.
    OffsetOf(Ty, Box<[u32]>),
    Asm(Rc<Asm>, Box<[AsmOperand]>),
    /// Calls a function without a value, or stops.
    Panic(Option<Id>),
}

/// 128 bits that need no more than the alignment of the rest, as there are very many expressions.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Number([u32; 4]);

impl Number {
    pub fn get(self) -> u128 {
        let [a, b, c, d] = self.0.map(u128::from);
        a | b << 32 | c << 64 | d << 96
    }
}
impl From<u128> for Number {
    fn from(n: u128) -> Self {
        Number([0, 32, 64, 96].map(|k| (n >> k) as u32))
    }
}
impl std::fmt::Debug for Number {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.get().fmt(f)
    }
}

/// The template, the arguments, and which of them are shown how.
#[derive(Clone, Debug)]
pub struct Format {
    pub template: Rc<[u8]>,
    pub args: Vec<Id>,
    pub uses: Vec<(u32, Show)>,
}

/// `asm!`, or `naked_asm!`.
#[derive(Debug)]
pub struct Asm {
    pub text: String,
    pub options: Vec<String>,
    pub naked: bool,
}

#[derive(Clone, Debug)]
pub struct AsmOperand {
    pub role: ftl_expand::asm::Role,
    /// The class or, in quotes, the name.
    pub reg: Box<str>,
    pub name: Option<Box<str>>,
    pub late: bool,
    pub input: Option<Id>,
    pub output: Option<Id>,
}

impl E {
    /// Whether its place in the source may have to be known.
    pub fn may_panic(&self) -> bool {
        // For the message about it.
        matches!(
            self,
            E::Missing(_)
                | E::Await(_)
                | E::Call(..)
                | E::CallTrait(..)
                | E::Index(..)
                | E::OverIndex(..)
                | E::OverDeref(_)
                | E::Bin(..)
                | E::AssignOp(..)
                | E::Neg(_)
                | E::Try(..)
                | E::Panic(_)
                | E::For(..)
                // `[x; 0]` destroys `x`.
                | E::Repeat(_)
        )
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Show {
    Display,
    Debug,
    Octal,
    LowerHex,
    UpperHex,
    Pointer,
    Binary,
    LowerExp,
    UpperExp,
    Usize,
}

#[derive(Clone, Debug)]
pub enum Stmt {
    /// Pattern, value, and what happens if it does not match.
    Let(Pid, Option<Id>, Option<Id>),
    /// `super let`, whose variables live as long as temporaries around the block.
    Super(Pid, Option<Id>),
    Expr(Id),
}

#[derive(Clone, Debug)]
pub enum P {
    Wild,
    /// A name, how it is bound, and what else has to match.
    Bind(u32, By, Option<Pid>),
    Value(Id),
    Range(Option<Id>, Option<Id>, bool),
    /// Struct or variant, and the fields.
    Adt(u32, Vec<(u32, Pid)>),
    Tuple(Vec<(u32, Pid)>),
    /// Before `..`, what `..` is, and after.
    Slice(Vec<Pid>, Option<Pid>, Vec<Pid>),
    Or(Vec<Pid>),
    Deref(Pid),
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum By {
    Value,
    Ref,
    RefMut,
}

/// See `Tree::number`.
pub const ANON: u32 = 1 << 31;

#[derive(Default)]
pub struct Tree {
    pub owner: u32,
    /// What `Cx::tree` finds it by: the owner, or `ANON` and the number of a constant in a type.
    pub number: u32,
    pub exprs: Vec<Expr>,
    pub pats: Vec<Pat>,
    pub params: Vec<(Pid, Ty)>,
    pub ret: Ty,
    pub root: Id,
    /// The type of each local.
    pub locals: Vec<(u32, Ty)>,
    pub problems: Vec<(u32, u32, Cow<'static, str>)>,
    /// The tree and node of what may panic, by the number of its expression, which goes up.
    pub at: Vec<(Id, u32, u32)>,
    /// Blocks and `if`s that macros of a crate with another edition wrote, with that edition.
    pub editions: Vec<(Id, u32)>,
}

pub struct Closure {
    pub owner: u32,
    /// `Tree::number` of the body that it is in.
    pub tree: u32,
    pub params: List,
    pub ret: Ty,
    /// Of the parameters.
    pub pats: Vec<Pid>,
    pub body: Id,
    pub is_move: bool,
    pub edition: u32,
    pub future: Future,
}
/// What a `Closure` is if it is no closure, but code that runs when it is polled. It has no
/// parameters, and `ret` is what comes out at the end.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Future {
    No,
    /// An `async` block.
    Block,
    /// The body of an `async fn`, with the parameters.
    Fn,
    /// The body of an `async` closure, of this number.
    Closure(u32),
}

impl E {
    /// The bytes of what it refers to.
    pub fn weight(&self) -> usize {
        use ftl_alloc::of_vec;
        match self {
            E::Adt(_, l, _) => size_of_val(&**l),
            E::Tuple(l) | E::Array(l) | E::Call(_, l) | E::CallTrait(_, _, l) => size_of_val(&**l),
            E::Block(l, _) => size_of_val(&**l),
            E::Match(_, l) => size_of_val(&**l),
            E::Format(f) => size_of::<Format>() + f.template.len() + of_vec(&f.args) + of_vec(&f.uses),
            _ => 0,
        }
    }
}

impl Tree {
    /// Whether there are closures or `async` blocks in it, which are functions of their own.
    pub fn has_more(&self) -> bool {
        self.exprs.iter().any(|x| matches!(x.e, E::Closure(_)))
    }
    /// Gives back the room for more, once nothing is added.
    pub fn shrink(&mut self) {
        debug_assert!(self.at.iter().map(|p| p.0).eq((0..self.exprs.len() as Id).filter(|&k| self.exprs[k as usize].e.may_panic())));
        self.exprs.shrink_to_fit();
        self.pats.shrink_to_fit();
        self.locals.shrink_to_fit();
        self.at.shrink_to_fit();
        self.editions.shrink_to_fit();
    }
}
