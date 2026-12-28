use crate::lex::Tokens;

/// Index of a node; 0 stands for "none".
pub type Id = u32;

/// `tok` is the token a node is about. `a` and `b` are nodes unless noted; `[x]` is a list, an index
/// into `Ast::extra` where the length is followed by the elements. `{x, y}` is a list with a fixed
/// meaning per place.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
#[repr(u8)]
pub enum Kind {
    None,
    /// `a`: [items].
    File,
    /// `#[..]`: `tok` is the opening bracket.
    Attr,
    /// Wraps what the attributes are on. `a`: [attributes], `b`: the thing. `tok` is the token after it.
    With,
    /// `tok`: `pub`, `a`: first token of the restriction's bracket or 0.
    Vis,

    // Items. `a` is {visibility, ..} unless noted, `tok` the name.
    /// {vis, generics, [params], return type, body, qualifiers as bits}
    Fn,
    /// `b`: type. `a`: pattern, or none in a declaration without names.
    Param,
    /// `self`: `b`: type. `a` is a number: 1 for `&self`, 2 for `mut`, 4 if there is a lifetime.
    SelfParam,
    /// `...`
    Variadic,
    /// {vis, generics, body}, where the body is `Fields`, `Tuple` or none.
    Struct,
    Union,
    /// {vis, generics, [variants]}
    Enum,
    /// `a`: body, `b`: value.
    Variant,
    /// `a`: [Field]
    Fields,
    /// `a`: [Field]
    Tuple,
    /// `a`: visibility, `b`: type. `tok` is the name, or where the type starts.
    Field,
    /// {vis, generics, [bounds], [items] or 0, qualifiers}
    Trait,
    /// {generics, trait or 0, type, [items], qualifiers, vis}
    Impl,
    /// {vis, generics, [bounds], type}
    TypeAlias,
    /// {vis, generics, type, value}
    Const,
    /// {vis, type, value, is mutable}
    Static,
    /// {vis, [items]}, or {vis, 0} when in another file.
    Mod,
    /// {vis, tree}
    Use,
    /// `a`: path or none, `b`: [UseTree] for `{..}`. `tok` is `*`, `{` or the alias.
    UseTree,
    /// {vis, alias token}
    ExternCrate,
    /// `a`: [items], `b`: token of the ABI or 0.
    ExternBlock,
    /// `macro_rules! name {..}` and `macro name..`. `a`: visibility, `b`: opening bracket.
    MacroDef,

    // Generics.
    /// `a`: [parameters], `b`: [where predicates]
    Generics,
    /// `a`: [bounds]
    LifetimeParam,
    /// `a`: [bounds], `b`: default
    TypeParam,
    /// `a`: type, `b`: default
    ConstParam,
    /// `a`: type or lifetime, `b`: [bounds]
    Where,
    Lifetime,
    /// `for<..>`. `a`: [parameters], `b`: what it is on
    ForAll,
    /// `a`: path; `tok` is a modifier such as `?` or `const`, or the path's start.
    Bound,
    /// `use<..>`
    Capture,

    // Paths.
    /// `a`: [Segment]. `b`: `QSelf` or none. `tok` is `::` if the path starts with one.
    Path,
    /// `a`: [arguments] or 0, `b`: return type of the `Fn(A) -> B` form.
    Segment,
    /// `<a as b>`
    QSelf,
    /// `Name = x` or, with `b`: `Name: [bounds]`, in arguments: `[Name, x]`. The name may have
    /// arguments, too.
    Assoc,

    // Types. Paths and macro calls appear as they are.
    Never,
    Infer,
    TupleType,
    /// `b`: length
    Array,
    Slice,
    /// `a`: type, `b`: lifetime token or 0. `tok` is `&`; `RefMut` is `&mut`.
    Ref,
    RefMut,
    PtrConst,
    PtrMut,
    /// `a`: [Param], `b`: return type
    FnPtr,
    /// `a`: [bounds]
    Dyn,
    ImplTrait,

    // Patterns. Paths, literals and macro calls appear as they are.
    Wild,
    /// `..`
    Rest,
    /// `a`: pattern after `@`, `b` is a number: 1 for `ref`, 2 for `mut`, 4 for a second `mut`.
    Bind,
    /// `a`: [patterns]
    Or,
    TuplePat,
    SlicePat,
    /// `a`: path, `b`: [patterns]
    CallPat,
    /// `a`: path, `b`: [FieldPat or Rest]
    StructPat,
    /// `a`: pattern
    FieldPat,
    RefPat,
    RefMutPat,
    BoxPat,

    // Expressions.
    Literal,
    /// `a`: function, `b`: [arguments]
    Call,
    /// `a`: receiver, `b`: {segment, [arguments]}
    Method,
    /// `tok`: the name or number. `b` is 1 or 2 for the part of a number like the `0.1` of `x.0.1`.
    FieldOf,
    /// `a[b]`
    Index,
    /// `a?`
    Try,
    Await,
    /// Binary operators: `a` op `b`; `tok` is the operator's first character.
    Mul,
    Div,
    Rem,
    Add,
    Sub,
    Shl,
    Shr,
    BitAnd,
    BitXor,
    BitOr,
    Eq,
    Ne,
    Lt,
    Gt,
    Le,
    Ge,
    And,
    LogicOr,
    Assign,
    /// `a op= b`; `tok` is the operator's first character.
    AssignOp,
    /// Either end may be missing.
    Range,
    RangeInclusive,
    Neg,
    Not,
    Deref,
    /// `&raw const a` and `&raw mut a`
    RawConst,
    RawMut,
    /// `a as b`
    Cast,
    /// `a`: [expressions]
    TupleExpr,
    ArrayExpr,
    /// `[a; b]`
    Repeat,
    /// `a`: path, `b`: [FieldInit, and at last a `Base`]
    StructExpr,
    /// `a`: value, or none for `Foo { name }`
    FieldInit,
    Base,
    Paren,
    /// `a`: [statements], where the value is a last statement that is not a `Semi`. `b` is the token
    /// of what comes before it: `unsafe`, `const`, `async`, `try`, `gen` or a label.
    Block,
    /// `a`: expression with a `;` after it
    Semi,
    /// {pattern, type, value, else block}
    Let,
    /// `let a = b` as a condition
    LetCond,
    /// {condition, block, else}
    If,
    /// `a`: scrutinee, `b`: [Arm]
    Match,
    /// {pattern, guard, body}
    Arm,
    /// {condition, block, label}, where a label is its token and one more, or 0
    While,
    /// {pattern, iterator, block, label}
    For,
    /// `a`: block, `b`: label
    Loop,
    /// {[Param], return type, body, qualifiers}
    Closure,
    Return,
    /// `b`: label
    Break,
    Continue,
    Yield,
    Become,
    Yeet,
    /// `builtin # name(..)`, which only the library's macros write. `b`: opening bracket.
    Builtin,
    /// `a`: path, `b`: opening bracket of the arguments
    MacroCall,
}

#[derive(Clone, Copy, Debug)]
pub struct Node {
    pub kind: Kind,
    pub tok: u32,
    pub a: u32,
    pub b: u32,
}

/// What matters to macro expansion and to finding files, in the order of the source.
#[derive(Clone, Copy, Debug)]
pub struct Event {
    pub what: What,
    pub node: Id,
    /// The end of the block or module that a `macro_rules!` here is visible in; `u32::MAX` if that is
    /// the whole file.
    pub end: u32,
    /// [attributes] of an item.
    pub attrs: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum What {
    Def,
    /// `mod name;`
    File,
    /// `mod name {` and its `}`. `node` is the name's token.
    Open,
    Close,
    Call(As),
}

/// What a sequence of tokens is read as.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum As {
    Items,
    Statements,
    Expr,
    Type,
    Pattern,
    /// Expressions separated by commas; the root is an `ArrayExpr`.
    Exprs,
}

pub struct Ast {
    pub root: Id,
    pub events: Vec<Event>,
    pub tokens: Tokens,
    pub nodes: Vec<Node>,
    pub extra: Vec<u32>,
}

impl Ast {
    /// Gives back the room for more.
    pub fn shrink(&mut self) {
        self.events.shrink_to_fit();
        self.nodes.shrink_to_fit();
        self.extra.shrink_to_fit();
        let t = &mut self.tokens;
        t.kind.shrink_to_fit();
        [&mut t.start, &mut t.data, &mut t.from].into_iter().for_each(Vec::shrink_to_fit);
    }
    pub fn list(&self, at: u32) -> &[u32] {
        let n = self.extra[at as usize] as usize;
        &self.extra[at as usize + 1..][..n]
    }
}
