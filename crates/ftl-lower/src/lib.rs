//! Makes code from checked bodies. Everything is made when something asks for it: a symbol is
//! declared where it is used, and gets its function or data when code for it is needed, or when a
//! constant has to be evaluated.

mod asm;
mod body;
mod capture;
mod drops;
mod future;
mod helper;
mod inplace;
mod interp;
mod intrinsic;
mod known;
mod layout;
mod ops;
mod pattern;
mod shim;
mod simd;
mod vector;
mod x86;

use std::collections::{BTreeMap, VecDeque};
use std::rc::Rc;

use ftl_ir::{Callee, Data, DataReloc, Def, Function, Linkage, Module, Op, Packed, Sym};
use ftl_resolve::Map;
use ftl_syntax::Kind as K;
use ftl_types::infer::{Need, Tri};
use ftl_types::items::{Bounds, Cx};
use ftl_types::tree::{ANON, Id};
use ftl_types::ty::*;
use helper::Helper;

pub use capture::{Capture, How};
pub use interp::answer_questions;
pub use layout::{Abi, Layout, Niche, Tag};

/// What a symbol stands for.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub enum Item {
    Fn(u32, List),
    /// A function with `#[track_caller]`: takes the place of the call first. The `Fn` of it is what
    /// pointers point to.
    Tracked(u32, List),
    /// The body of a closure: takes a pointer to the closure, and its parameters.
    Closure(Ty),
    /// A function for those that call it by the rules of C.
    ForC(u32, List),
    /// A closure without captures as a function pointer.
    ClosurePtr(Ty),
    /// `Future::poll` of code that the language makes a future of. Without a context it is destroyed.
    Poll(Ty),
    /// The constructor of a struct or variant as a function.
    Constructor(u32, List),
    /// Destroys the value at a pointer.
    Drop(Ty),
    /// `Clone::clone` of a tuple, closure or function.
    Clone(Ty),
    /// A method of `Fn`, `FnMut` or `FnOnce` for a type that can be called. `self` is always a pointer.
    Call(u32, Ty),
    /// A method that takes `self` by value, called through a trait object.
    ByPointer(u32, List),
    /// A method of `dyn Trait` as a function.
    Virtual(u32, List),
    /// The table of methods: the type, and the trait object.
    Table(Ty, Ty),
    Const(u32, List),
    /// A constant in a type.
    Anon(u32, List),
    /// An expression in the body of an item, evaluated before the program runs.
    Promoted(u32, Id, List),
    Static(u32),
    /// Text and other bytes.
    Bytes(Rc<[u8]>),
    /// Something outside.
    Foreign(String),
    /// Where the address of a static is that may not exist.
    Address(u32),
    Main(u32),
    /// Calls a function with an argument, and another one if that panics.
    Try,
    /// Data that a constant refers to.
    Anonymous(u32),
}

/// The functions that an allocator is made of, after `__rdl_` or `__rg_`.
pub const ALLOCATOR: [&str; 4] = ["alloc", "dealloc", "realloc", "alloc_zeroed"];

/// What a call of a function leads to.
#[derive(Clone, Copy, Debug)]
pub enum Target {
    Fn(u32, List),
    /// A type that can be called: the method of `Fn*` and the type.
    Call(u32, Ty),
    Clone(Ty),
    Poll(Ty),
    Virtual(u32, List),
    Constructor(u32, List),
    Intrinsic(u32, List),
}

pub struct Low<'a> {
    pub c: Cx<'a>,
    pub m: Module,
    /// In the order of the symbols.
    pub items: Vec<Item>,
    /// All items by hash, as in `Types`: a part of the hash, and the symbol.
    by_item: Vec<(u32, Sym)>,
    /// Those that stand for another one.
    syms: std::collections::HashMap<Item, Sym>,
    monos: Map<(Ty, List), Ty>,
    layouts: Map<Ty, Rc<Layout>>,
    /// Each layout once: very many types look the same.
    shapes: std::collections::HashSet<Rc<Layout>, std::hash::BuildHasherDefault<ftl_resolve::Fx>>,
    reprs: Map<u32, layout::Repr>,
    discriminants: Map<u32, Vec<u128>>,
    drops: Map<Ty, bool>,
    futures: future::Futures,
    /// Types whose answer is being worked out, and the outermost one of them that was asked for again.
    dropping: Vec<Ty>,
    drop_cycle: usize,
    targets: Map<(u32, List), Target>,
    /// How large each function is that calls can be replaced by.
    small: Map<u32, Option<u32>>,
    captured: Map<u32, Rc<capture::Captures>>,
    /// Functions with `#[track_caller]`.
    tracked: Map<u32, bool>,
    tables: Map<Ty, Rc<Vec<shim::Slot>>>,
    /// Functions with a fixed name that crates define for others.
    exported: std::collections::HashMap<String, u32>,
    /// The library's `__rdl_alloc` and so on.
    allocators: Vec<u32>,
    interp: interp::Memory,
    /// Assembly by the symbol of the function, and the functions with `#[naked]` that are not written yet.
    asm: Map<Sym, asm::Piece>,
    naked: Map<Sym, (u32, List)>,
    in_naked: Option<asm::Piece>,
    /// By definition, see `flags`.
    flags: std::cell::RefCell<Vec<u16>>,
    /// The first crate that is not the library, once that is prepared.
    own: Option<u32>,
    /// Crates of earlier builds that are not part of this one, by number, see `go_on_without`.
    gone: Vec<bool>,
    /// Crates with functions or statics that others have found by their names.
    pub lent: std::collections::HashSet<u32>,
    /// Whether everything stays for the next build, in which some crates may be other ones.
    pub stays: bool,
    /// Whether `__rdl_alloc` and so on are at the moment those of a program.
    has_allocator: bool,
    /// `1` while a constant is evaluated.
    pub in_const: Sym,
    /// What could not be made, and how often.
    pub problems: BTreeMap<String, usize>,
    /// Around the item being made, for messages.
    pub making: Vec<Item>,
    /// What is ready from an earlier time.
    stayed: Stayed,
    /// The machine code of functions that are optimized, and the objects of earlier builds.
    pub parts: ftl_x64::Parts,
    /// What `program` started with, and what it made, by symbol.
    starts: Vec<Sym>,
    made: Vec<u32>,
    /// Statics with `#[used]`.
    needed: Vec<u32>,
    /// What was in `global_asm!` of the program.
    pub globals: String,
    /// Whether a panic goes through the functions that called, and does not stop the program.
    pub unwinds: bool,
    /// The names that code in other languages can use.
    pub exports: Vec<String>,
    /// Whether functions are simplified as soon as they are made.
    pub prepares: bool,
    /// `FTL_VERIFY` checks each function as soon as it is made.
    verifies: bool,
    /// How many definitions `find_exported` has seen.
    searched: u32,
}

/// What the image that this run started from has, by symbol: it is optimized, and so is all that it refers to.
/// These are few and dense tables, as a build after a small change has no time to look at each function.
#[derive(Default)]
struct Stayed {
    /// Where in `refs` that begins which the symbol refers to, and how much it is. `u32::MAX` for others.
    spans: Vec<(u32, u32)>,
    refs: Vec<Sym>,
    /// What the objects refer to that each build writes again, see `ftl_x64::is_apart`.
    apart: Vec<Sym>,
    /// Assembly that there are objects of.
    asm: std::collections::HashSet<Sym>,
    /// The sizes of functions.
    sizes: Vec<Option<u32>>,
    /// Some functions as they were before, to evaluate constants with.
    raw: Map<u32, Box<Packed>>,
    /// Constants by what they are.
    equal: std::collections::HashMap<u128, Sym>,
}

impl Stayed {
    fn has(&self, s: Sym) -> bool {
        self.spans.get(s.idx()).is_some_and(|p| p.0 != u32::MAX)
    }
    fn refs(&self, s: Sym) -> &[Sym] {
        let (from, n) = self.spans[s.idx()];
        &self.refs[from as usize..][..n as usize]
    }
    fn add(&mut self, s: Sym, size: Option<u32>, refs: impl Iterator<Item = Sym>) {
        let n = self.spans.len().max(s.idx() + 1);
        self.spans.resize(n, (u32::MAX, 0));
        self.sizes.resize(n, None);
        let from = self.refs.len();
        self.refs.extend(refs);
        self.spans[s.idx()] = (from as u32, (self.refs.len() - from) as u32);
        self.sizes[s.idx()] = size;
    }
    fn leave(&mut self, s: Sym) {
        if self.has(s) {
            (self.spans[s.idx()], self.sizes[s.idx()]) = ((u32::MAX, 0), None);
        }
    }
}

/// What `make_ready` leaves for `stay`.
#[derive(Default)]
pub struct Aside {
    /// The symbols of the program that were not there before.
    new: Vec<usize>,
    /// The sizes of the functions, by symbol.
    sizes: Vec<Option<u32>>,
    /// What the program needs and no object of an earlier build has, but for the symbols in `apart`.
    pub wanted: Vec<u32>,
    /// See `ftl_x64::is_apart`.
    pub apart: Vec<u32>,
    /// Assembly that no object has.
    pub asm: std::collections::HashSet<Sym>,
    /// How many functions were optimized before.
    pub ready: usize,
}

/// With more functions than this, the memory of all that came before is given back to the system
/// ahead of the optimizer.
pub const MANY: usize = 20_000;
/// How many are made before a second thread helps, which takes a moment to start.
const ALONE: usize = 500;
/// The size of tables with answers that can be found again.
const AT_MOST: usize = 1 << 20;

impl<'a> Low<'a> {
    pub fn new(c: Cx<'a>) -> Self {
        let mut l = Self::empty(c);
        l.extend();
        l
    }
    /// Without the names that functions export, which take a look at everything: they come when one is needed.
    fn empty(c: Cx<'a>) -> Self {
        let mut m = Module::default();
        let in_const = m.declare("ftl.in_const", Linkage::Import);
        let mut l = Low {
            c,
            m,
            items: vec![Item::Foreign("ftl.in_const".into())],
            by_item: vec![],
            syms: Default::default(),
            monos: Map::default(),
            layouts: Map::default(),
            shapes: Default::default(),
            reprs: Map::default(),
            discriminants: Map::default(),
            drops: Map::default(),
            futures: future::Futures::default(),
            dropping: vec![],
            drop_cycle: usize::MAX,
            targets: Map::default(),
            small: Map::default(),
            captured: Map::default(),
            tracked: Map::default(),
            tables: Map::default(),
            exported: Default::default(),
            allocators: vec![],
            interp: Default::default(),
            asm: Default::default(),
            naked: Default::default(),
            in_naked: None,
            flags: Default::default(),
            own: None,
            gone: vec![],
            lent: Default::default(),
            stays: false,
            has_allocator: false,
            exports: vec![],
            in_const,
            unwinds: true,
            prepares: std::env::var_os("FTL_NOOPT").is_none(),
            verifies: std::env::var_os("FTL_VERIFY").is_some(),
            problems: BTreeMap::new(),
            making: vec![],
            stayed: Stayed::default(),
            parts: Default::default(),
            starts: vec![],
            made: vec![],
            needed: vec![],
            globals: String::new(),
            searched: 1,
        };
        l.start();
        l
    }
    /// Makes room for more before an image is made: as many `times` as there are items, and one `part`th of
    /// all else.
    pub fn reserve(&mut self, times: usize, part: usize) {
        self.c.reserve(part);
        let n = if part > 1 { self.items.len() / part } else { times * self.items.len() };
        self.items.reserve(n);
        self.room_for_items(self.items.len() + n);
        self.m.syms.reserve(n);
        self.monos.reserve(n);
        self.layouts.reserve(n);
        self.targets.reserve(n);
    }
    /// Goes on after `Cx::extend`.
    pub fn extend(&mut self) {
        self.start();
        self.find_exported();
    }
    fn start(&mut self) {
        let c = &mut self.c;
        c.clear();
        c.revealing = true;
        c.i.env = Rc::new(Bounds::default());
        c.i.krate = c.r.s.crates.len() as u32 - 1;
    }
    pub fn problem(&mut self, what: &str) {
        // The function being made, if the message does not say where in the source it is.
        let place = match self.making.last() {
            Some(i) if !what.contains(".rs:") || std::env::var_os("FTL_WHERE").is_some() => format!(" in {}", self.name(&i.clone())),
            _ => String::new(),
        };
        *self.problems.entry(format!("{what}{place}")).or_insert(0) += 1;
    }
    pub fn name_of(&self, d: u32) -> &str {
        self.c.r.s.names.get(self.c.r.defs[d as usize].name)
    }
    /// Whether an item has an attribute, also as in `#[unsafe(..)]`; and its text after `=`.
    pub fn attribute(&self, d: u32, name: &str) -> Option<String> {
        let def = self.c.r.defs[d as usize];
        let ast = self.c.r.ast(def.ast);
        let t = &ast.tokens;
        for &x in ast.list(def.attrs) {
            let mut k = ast.nodes[x as usize].tok as usize + 1;
            if t.kind[k] != ftl_syntax::lex::IDENT {
                continue;
            }
            // `cfg_attr(a, b, c)`; only one of them is looked for.
            if self.c.r.s.names.get(t.data[k]) == "cfg_attr" {
                let end = t.data[k + 1] as usize;
                k += 2;
                if !self.c.r.s.holds(def.krate as usize, t, &mut k) {
                    continue;
                }
                while k < end && !(t.kind[k] == ftl_syntax::lex::IDENT && self.c.r.s.names.get(t.data[k]) == name) {
                    k = if t.kind[k] == b'(' { t.data[k] as usize + 1 } else { k + 1 };
                }
                if k >= end {
                    continue;
                }
            }
            if self.c.r.s.names.get(t.data[k]) == "unsafe" && t.kind[k + 1] == b'(' {
                k += 2;
            }
            if t.kind[k] == ftl_syntax::lex::IDENT && self.c.r.s.names.get(t.data[k]) == name {
                let value = t.kind[k + 1] == b'=' && t.kind[k + 2] == ftl_syntax::lex::TEXT;
                if !value {
                    return Some(String::new());
                }
                let text = ftl_expand::rules::text_of(&self.c.r.s.text, t.start[k + 2]);
                let text = String::from_utf8_lossy(&ftl_types::format::unescape(text)).into_owned();
                // This tells LLVM to leave the name as it is.
                return Some(text.trim_start_matches('\u{1}').into());
            }
        }
        None
    }
    /// The source from the name of an attribute to its end.
    pub fn attribute_text(&self, d: u32, name: &str) -> Option<String> {
        self.attribute(d, name)?;
        let def = self.c.r.defs[d as usize];
        let ast = self.c.r.ast(def.ast);
        let t = &ast.tokens;
        ast.list(def.attrs).iter().find_map(|&x| {
            let open = ast.nodes[x as usize].tok as usize;
            let close = t.data[open] as usize;
            let k = (open + 1..close).find(|&k| t.kind[k] == ftl_syntax::lex::IDENT && self.c.r.s.names.get(t.data[k]) == name)?;
            Some(self.c.r.s.written(def.ast, k..close))
        })
    }
    /// Functions and statics with a fixed name. To forget those of a crate, keep what this gave
    /// before the crate came and set it again.
    fn fixed_name(&self, d: u32) -> Option<String> {
        self.attribute(d, "export_name").filter(|n| !n.is_empty()).or_else(|| {
            (self.attribute(d, "no_mangle").is_some() || self.attribute(d, "rustc_std_internal_symbol").is_some()).then(|| self.name_of(d).to_string())
        })
    }
    fn find_exported(&mut self) {
        let from = std::mem::replace(&mut self.searched, self.c.r.defs.len() as u32);
        if from == self.searched {
            return;
        }
        for d in from..self.c.r.defs.len() as u32 {
            let def = self.c.r.defs[d as usize];
            if def.attrs == 0 || !matches!(def.kind, K::Fn | K::Static) || !self.has_body(d) {
                continue;
            }
            if def.kind == K::Static && self.attribute(d, "used").is_some() {
                self.needed.push(d);
            }
            if let Some(n) = self.fixed_name(d) {
                self.exported.insert(n, d);
            } else if def.kind == K::Fn && self.attribute(d, "alloc_error_handler").is_some() {
                self.exported.insert("__rg_alloc_error_handler".into(), d);
            }
        }
        if self.c.lang.panic_impl != 0 {
            // The handler that `core` calls.
            for d in from..self.c.r.defs.len() as u32 {
                if self.c.r.defs[d as usize].kind == K::Fn && self.has_body(d) && self.attribute(d, "panic_handler").is_some() {
                    self.exported.insert("panic_impl".into(), d);
                }
            }
        }
        self.allocators = ALLOCATOR.iter().filter_map(|n| self.exported.get(&format!("__rdl_{n}")).copied()).collect();
    }
    pub fn has_body(&self, d: u32) -> bool {
        let def = self.c.r.defs[d as usize];
        if !matches!(def.kind, K::Fn | K::Static | K::Const) {
            return false;
        }
        let ast = self.c.r.ast(def.ast);
        let l = ast.list(ast.nodes[def.node as usize].a);
        match def.kind {
            K::Fn => l[4] != 0,
            K::Static => l[2] != 0,
            K::Const => l[3] != 0,
            _ => false,
        }
    }

    // Types.

    /// A type for certain arguments, with nothing left to find out.
    pub fn mono(&mut self, t: Ty, args: List) -> Ty {
        if !self.c.t.has(t, PARAM | ALIAS | HIDDEN) {
            return t;
        }
        if let Some(&u) = self.monos.get(&(t, args)) {
            return u;
        }
        let s = self.c.t.subst(t, args);
        let u = self.concrete(s);
        // It only saves time, and in a large program it would hold millions.
        if self.monos.len() >= AT_MOST {
            self.monos.clear();
        }
        self.monos.insert((t, args), u);
        u
    }
    pub fn mono_list(&mut self, l: List, args: List) -> List {
        if !self.c.t.any(l, PARAM | ALIAS | HIDDEN) {
            return l;
        }
        let xs: Vec<Ty> = self.c.t.get(l).to_vec().into_iter().map(|t| self.mono(t, args)).collect();
        self.c.t.list(&xs)
    }
    fn concrete(&mut self, t: Ty) -> Ty {
        if !self.c.t.has(t, ALIAS | HIDDEN) {
            return t;
        }
        match self.c.t.kind(t) {
            Kind::Assoc(d, l) => {
                let l = self.concrete_list(l);
                let u = self.c.t.make(Kind::Assoc(d, l));
                let v = self.c.normalize(u);
                self.c.progress();
                let v = self.c.resolve(v);
                if v == u || self.c.t.has(v, INFER) {
                    let text = self.c.show(u);
                    self.problem(&format!("the type {text}"));
                    self.c.i.pending.clear();
                    return ERROR;
                }
                self.concrete(v)
            }
            Kind::Anon(n, l) => {
                let l = self.concrete_list(l);
                let i = Item::Anon(n, l);
                let of = self.source(&i).map_or(ERROR, |s| self.mono(s.ret, s.args));
                match self.known_value(i) {
                    Some(v) => self.c.t.number(v, of),
                    None => {
                        self.problem("a constant in a type");
                        ERROR
                    }
                }
            }
            Kind::Opaque(n, l) => {
                let l = self.concrete_list(l);
                if let Some(t) = self.of_trait(n, l) {
                    return self.concrete(t);
                }
                match self.c.reveal(n, l) {
                    Some(t) => self.concrete(t),
                    None => {
                        self.problem("what an `impl Trait` is");
                        ERROR
                    }
                }
            }
            _ => {
                let mut parts = vec![];
                self.c.t.map_parts(t, &mut |_, x| {
                    parts.push(x);
                    x
                });
                let new: Vec<Ty> = parts.iter().map(|&x| self.concrete(x)).collect();
                let mut k = 0;
                self.c.t.map_parts(t, &mut |_, _| {
                    k += 1;
                    new[k - 1]
                })
            }
        }
    }
    /// What an `impl Trait` that a trait's method returns is for an implementation.
    fn of_trait(&mut self, n: u32, l: List) -> Option<Ty> {
        let f = self.c.opaque[n as usize].2;
        let tr = self.c.around(f);
        if tr == 0 || self.c.r.defs[f as usize].kind != K::Fn || self.c.r.defs[tr as usize].kind != K::Trait {
            return None;
        }
        let Target::Fn(m, all) = self.target(f, l) else { return None };
        if m == f {
            return None;
        }
        let (says, is) = (self.c.sig(f).ret, self.c.sig(m).ret);
        let says = self.c.t.subst(says, l);
        let is = self.c.t.subst(is, all);
        self.c.same_part(says, is, n, 0)
    }
    fn concrete_list(&mut self, l: List) -> List {
        let xs: Vec<Ty> = self.c.t.get(l).to_vec().into_iter().map(|t| self.concrete(t)).collect();
        self.c.t.list(&xs)
    }
    pub fn holds(&mut self, d: u32, t: Ty) -> bool {
        d != 0 && self.c.has_trait(d, &[t]) == Tri::Yes
    }
    pub fn needs_drop(&mut self, t: Ty) -> bool {
        match self.c.t.kind(t) {
            Kind::Prim(_)
            | Kind::Never
            | Kind::Ref(..)
            | Kind::Ptr(..)
            | Kind::FnDef(..)
            | Kind::FnPtr(..)
            | Kind::Foreign(_)
            | Kind::Error
            | Kind::Pat(..) => return false,
            Kind::Dyn(..) => return true,
            Kind::Slice(t) => return self.needs_drop(t),
            Kind::Array(t, n) => return self.c.t.kind(n) != Kind::Const(0) && self.needs_drop(t),
            _ => {}
        }
        if let Some(&x) = self.drops.get(&t) {
            return x;
        }
        if self.future_of(t).is_some() {
            return true;
        }
        // One that contains itself does so through a type with `Drop`.
        if let Some(k) = self.dropping.iter().position(|&u| u == t) {
            self.drop_cycle = self.drop_cycle.min(k);
            return false;
        }
        let depth = self.dropping.len();
        self.dropping.push(t);
        let out = match self.c.t.kind(t) {
            Kind::Tuple(l) => self.c.t.get(l).to_vec().into_iter().any(|t| self.needs_drop(t)),
            Kind::Closure(..) => self.captures(t).iter().any(|c| self.needs_drop(c.ty)),
            Kind::Adt(d, _) if d == self.c.lang.manually_drop || d == self.c.lang.phantom_data => false,
            Kind::Adt(d, args) => match self.c.r.defs[d as usize].kind {
                K::Union => self.drop_impl(d).is_some(),
                _ if self.drop_impl(d).is_some() => true,
                K::Struct => self.field_types(d, args).into_iter().any(|t| self.needs_drop(t)),
                _ => self.variants(d).into_iter().any(|v| self.field_types(v, args).into_iter().any(|t| self.needs_drop(t))),
            },
            _ => false,
        };
        self.dropping.pop();
        // "No" is not final while it depends on a type further out.
        if out || self.drop_cycle >= depth {
            self.drops.insert(t, out);
        }
        if self.drop_cycle >= depth {
            self.drop_cycle = usize::MAX;
        }
        out
    }
    /// The `Drop` impl of a type.
    pub fn drop_impl(&self, d: u32) -> Option<u32> {
        self.c.by_trait.get(&(self.c.lang.drop, d)).and_then(|v| v.first().copied())
    }
    pub fn is_box(&self, t: Ty) -> bool {
        matches!(self.c.t.kind(t), Kind::Adt(d, _) if d == self.c.lang.owned_box)
    }
    pub fn pointee(&self, t: Ty) -> Ty {
        match self.c.t.kind(t) {
            Kind::Ref(_, t) | Kind::Ptr(_, t) => t,
            Kind::Adt(_, l) if self.is_box(t) => self.c.t.at(l, 0),
            _ => ERROR,
        }
    }

    // Which function a call means.

    pub fn is_foreign(&self, d: u32) -> bool {
        let def = self.c.r.defs[d as usize];
        def.kind == K::Fn && (!self.has_body(d) || self.is_naked(d)) && !matches!(self.c.r.defs[self.c.around(d) as usize].kind, K::Trait | K::Impl)
    }
    pub fn target(&mut self, d: u32, args: List) -> Target {
        if let Some(&t) = self.targets.get(&(d, args)) {
            return t;
        }
        let t = self.find_target(d, args);
        if self.targets.len() >= AT_MOST {
            self.targets.clear();
        }
        self.targets.insert((d, args), t);
        t
    }
    fn find_target(&mut self, d: u32, args: List) -> Target {
        let def = self.c.r.defs[d as usize];
        if def.kind != K::Fn {
            if !matches!(def.kind, K::Struct | K::Variant) {
                self.problem("a call of something that is no function");
            }
            return Target::Constructor(d, args);
        }
        let of = self.c.around(d);
        if of == 0 || self.c.r.defs[of as usize].kind != K::Trait {
            if self.flags(d) & inplace::flag::INTRINSIC != 0 {
                return Target::Intrinsic(d, args);
            }
            return Target::Fn(d, args);
        }
        let n = self.c.generics(of).identity.len();
        let this = self.c.t.at(args, 0);
        let k = self.c.t.kind(this);
        let l = &self.c.lang;
        if [l.call, l.call_mut, l.fn_once, l.async_fn, l.async_fn_mut, l.async_fn_once].contains(&of)
            && matches!(k, Kind::FnDef(..) | Kind::FnPtr(..) | Kind::Closure(..))
        {
            return Target::Call(d, this);
        }
        if of == l.future_trait && self.future_of(this).is_some() {
            return Target::Poll(this);
        }
        if of == l.clone && matches!(k, Kind::Tuple(_) | Kind::Closure(..) | Kind::FnDef(..) | Kind::FnPtr(..)) && self.name_of(d) == "clone" {
            return Target::Clone(this);
        }
        if (of == l.fn_addr_trait || of == l.fn_ptr_trait) && matches!(k, Kind::FnPtr(..)) && !self.has_body(d) {
            return Target::Intrinsic(d, args);
        }
        // Before implementations for every type, such as that of `Any`.
        if let Kind::Dyn(..) = k
            && self.slot(this, d).is_some()
        {
            return Target::Virtual(d, args);
        }
        let xs = self.c.t.get(args).to_vec();
        let trait_args = self.c.t.list(&xs[..n]);
        if let Some((item, first)) = self.item_for(of, trait_args, d) {
            let mut all = self.c.t.get(first).to_vec();
            all.extend_from_slice(&xs[n..]);
            let all = self.c.t.list(&all);
            if self.is_tracked(d) {
                self.tracked.insert(item, true);
            }
            return Target::Fn(item, all);
        }
        if !self.has_body(d) {
            let text: Vec<String> = xs.iter().map(|&t| self.c.show(t)).collect();
            self.problem(&format!("no implementation of {} for {}", self.name_of(d), text.join(", ")));
        }
        Target::Fn(d, args)
    }
    /// Whether a function has to know where it is called.
    pub fn is_tracked(&mut self, d: u32) -> bool {
        if let Some(&t) = self.tracked.get(&d) {
            return t;
        }
        let t = self.flags(d) & inplace::flag::TRACKED != 0 && self.c.lang.panic_location != 0;
        self.tracked.insert(d, t);
        t
    }
    /// The item of an impl that is meant by one of a trait, with the arguments of the impl.
    pub fn item_for(&mut self, of: u32, args: List, item: u32) -> Option<(u32, List)> {
        let def = self.c.r.defs[item as usize];
        for (i, l) in self.impls_for(of, args) {
            if let Some(x) = self.c.item(i, def.name, def.kind != K::TypeAlias) {
                return Some((x, l));
            }
        }
        None
    }
    /// All impls for these types, the most special one first.
    fn impls_for(&mut self, of: u32, args: List) -> Vec<(u32, List)> {
        let Some(k) = ftl_types::items::key(self.c.t.kind(self.c.t.at(args, 0))) else { return vec![] };
        let mut all: Vec<u32> = self.c.by_trait.get(&(of, k)).into_iter().flatten().copied().collect();
        all.extend(self.c.blanket.get(&of).into_iter().flatten());
        let mut out: Vec<(u32, List)> = vec![];
        for i in all {
            if self.c.implementation(i).negative {
                continue;
            }
            let from = self.c.i.pending.len();
            let mut found = None;
            self.c.commit(|s| {
                let Some(l) = s.match_impl(i, args).filter(|&l| !s.lacks_auto(i, l)) else { return false };
                s.need_bounds(i, l);
                let needs: Vec<Need> = s.i.pending[from..].to_vec();
                if let Some(&w) = needs.iter().find(|&&w| s.holds(w, 1) == Tri::No) {
                    if std::env::var_os("FTL_TYPES").is_some() {
                        let is = if let Need::Equal(d, l, _) = w {
                            let l = s.resolve_list(l);
                            let t = s.t.make(Kind::Assoc(d, l));
                            let t = s.normalize(t);
                            let mut t = s.resolve(t);
                            while let Kind::Opaque(n, l) = s.t.kind(t)
                                && let Some(u) = s.reveal(n, l)
                            {
                                t = s.resolve(u)
                            }
                            s.show(t)
                        } else {
                            String::new()
                        };
                        let (this, w) = (s.t.at(args, 0), s.show_need(w));
                        eprintln!("not for {}: {w}, but {is}", s.show(this));
                    }
                    return false;
                }
                // Bounds on associated types decide the rest of the arguments.
                s.progress();
                found = Some(s.resolve_list(l));
                true
            });
            self.c.i.pending.truncate(from);
            self.c.i.failed.clear();
            if let Some(l) = found {
                let l = self.concrete_list(l);
                out.push((i, l));
            }
        }
        if out.len() > 1 {
            let mut sorted: Vec<(u32, List)> = vec![];
            for x in out {
                let at = sorted.iter().position(|y| self.is_special(x.0, y.0)).unwrap_or(sorted.len());
                sorted.insert(at, x);
            }
            out = sorted;
        }
        out
    }
    /// Whether everything that the impl `i` is for, `j` is for too.
    fn is_special(&mut self, i: u32, j: u32) -> bool {
        let b = self.c.bounds(i);
        let env = Rc::new(self.c.elaborate(&b));
        let old = std::mem::replace(&mut self.c.i.env, env);
        let from = self.c.i.pending.len();
        let (_, l) = self.c.implementation(i).of.unwrap();
        let yes = self.c.probe(|s| {
            let Some(m) = s.match_impl(j, l) else { return false };
            s.need_bounds(j, m);
            let needs: Vec<Need> = s.i.pending[from..].to_vec();
            needs.iter().all(|&w| s.holds(w, 1) == Tri::Yes)
        });
        self.c.i.pending.truncate(from);
        self.c.i.failed.clear();
        self.c.i.env = old;
        yes
    }

    // Symbols.

    pub fn name(&mut self, i: &Item) -> String {
        let show = |t: Ty| self.c.show(t);
        match *i {
            Item::Closure(t) => format!("closure {}", show(t)),
            Item::ClosurePtr(t) => format!("closure as fn {}", show(t)),
            Item::ForC(d, _) => format!("{} for C", self.name_of(d)),
            Item::Drop(t) => format!("drop {}", show(t)),
            Item::Clone(t) => format!("clone {}", show(t)),
            Item::Poll(t) => format!("poll {}", show(t)),
            Item::Call(_, t) => format!("call {}", show(t)),
            Item::Table(t, u) => format!("table {} as {}", show(t), show(u)),
            Item::Fn(d, l) | Item::Tracked(d, l) | Item::Constructor(d, l) | Item::ByPointer(d, l) | Item::Virtual(d, l) | Item::Const(d, l) => {
                let args: Vec<String> = self.c.t.get(l).to_vec().iter().map(|&t| show(t)).collect();
                let mut path = self.name_of(d).to_string();
                let mut p = self.c.r.defs[d as usize].parent;
                while p != 0 {
                    let def = self.c.r.defs[p as usize];
                    let name = match def.kind {
                        K::Impl => {
                            let t = self.c.implementation(p).this;
                            format!("<{}>", self.c.show(t))
                        }
                        K::File => self.c.r.s.crates[def.krate as usize].unit.name.clone(),
                        _ => self.name_of(p).to_string(),
                    };
                    path = format!("{name}::{path}");
                    p = def.parent;
                }
                if args.is_empty() { path } else { format!("{path}<{}>", args.join(", ")) }
            }
            Item::Anon(n, _) => format!("a constant in {}", self.name_of(self.c.anon[n as usize].0)),
            Item::Promoted(d, ..) => format!("part of {}", self.name_of(if d & ANON != 0 { self.c.anon[(d ^ ANON) as usize].0 } else { d })),
            Item::Static(d) | Item::Address(d) => self.name_of(d).to_string(),
            Item::Bytes(_) => "bytes".into(),
            Item::Foreign(ref n) => n.clone(),
            Item::Main(_) => "main".into(),
            Item::Try => "catch_unwind".into(),
            Item::Anonymous(n) => format!("data {n}"),
        }
    }
    fn room_for_items(&mut self, n: usize) {
        let size = (n * 4 / 3 + 1).next_power_of_two().max(1 << 12);
        if size <= self.by_item.len() {
            return;
        }
        let free = (0, Sym(u32::MAX));
        for x in std::mem::replace(&mut self.by_item, vec![free; size]).into_iter().filter(|x| x.1.0 != u32::MAX) {
            let mut k = x.0 as usize & (size - 1);
            while self.by_item[k].1.0 != u32::MAX {
                k = (k + 1) & (size - 1);
            }
            self.by_item[k] = x;
        }
    }
    /// The symbol of an item, or the place for it and its hash.
    fn find_item(&mut self, i: &Item) -> Result<Sym, (usize, u32)> {
        if self.items.len() * 4 >= self.by_item.len() * 3 {
            self.room_for_items(self.items.len() + 1);
        }
        let h = (std::hash::BuildHasher::hash_one(&std::hash::BuildHasherDefault::<ftl_resolve::Fx>::default(), i)) as u32;
        let mask = self.by_item.len() - 1;
        let mut k = h as usize & mask;
        loop {
            let (g, s) = self.by_item[k];
            if s.0 == u32::MAX {
                return Err((k, h));
            }
            if g == h && self.items[s.idx()] == *i {
                return Ok(s);
            }
            k = (k + 1) & mask;
        }
    }
    pub fn sym(&mut self, i: Item) -> Sym {
        static WHY: std::sync::LazyLock<Option<String>> = std::sync::LazyLock::new(|| std::env::var("FTL_WHY").ok());
        if let Some(why) = &*WHY {
            let name = self.name(&i);
            if name.contains(why.as_str()) {
                let by = self.making.last().cloned().map_or("the program".into(), |i| self.name(&i));
                eprintln!("{name} for {by}");
            }
        }
        if let Ok(s) = self.find_item(&i) {
            return s;
        }
        // Only these stand for others.
        if matches!(i, Item::Fn(..) | Item::Static(_))
            && let Some(&s) = self.syms.get(&i)
        {
            return s;
        }
        let i = match i {
            // Functions that are defined elsewhere under a fixed name.
            Item::Fn(d, l) if self.is_naked(d) => return self.naked(d, l),
            Item::Fn(d, l) if self.is_foreign(d) => {
                let name = self.attribute(d, "link_name").filter(|n| !n.is_empty()).unwrap_or_else(|| self.name_of(d).to_string());
                match self.definition(&name, d) {
                    // As a pointer it tells where it is declared, not where it is defined.
                    Some(f) if self.is_tracked(d) && self.is_tracked(f) => i,
                    Some(f) => return self.sym(Item::Fn(f, EMPTY)),
                    None => {
                        let s = self.sym(Item::Foreign(name));
                        self.syms.insert(Item::Fn(d, l), s);
                        return s;
                    }
                }
            }
            Item::Static(d) if !self.has_body(d) => {
                let name = self.attribute(d, "link_name").filter(|n| !n.is_empty()).unwrap_or_else(|| self.name_of(d).to_string());
                self.find_exported();
                match self.exported.get(&name).copied() {
                    Some(f) => {
                        self.lend(d, f);
                        return self.sym(Item::Static(f));
                    }
                    None => {
                        let weak = self.attribute(d, "linkage").is_some();
                        let s = self.sym(Item::Foreign(name));
                        if !weak {
                            return s;
                        }
                        // It holds the address of the symbol, which is null if nobody defines it.
                        self.m.syms[s.idx()].linkage = Linkage::ImportWeak;
                        let slot = self.sym(Item::Address(d));
                        let relocs = vec![DataReloc { at: 0, sym: s, addend: 0 }];
                        self.m.syms[slot.idx()].def = Def::Data(Box::new(Data { bytes: vec![0; 8], align: 8, writable: false, tls: false, relocs }));
                        self.syms.insert(Item::Static(d), slot);
                        return slot;
                    }
                }
            }
            Item::Fn(d, l) if d == self.c.lang.drop_glue => {
                let t = self.c.t.at(l, 0);
                if self.needs_drop(t) {
                    return self.sym(Item::Drop(t));
                }
                i
            }
            i => i,
        };
        let n = self.items.len();
        let (name, linkage) = match &i {
            Item::Foreign(n) => (n.clone(), Linkage::Import),
            Item::Main(_) => ("main".into(), Linkage::Export),
            Item::Fn(d, _) | Item::Tracked(d, _) => (format!("{}.{n}", self.name_of(*d)), Linkage::Local),
            Item::Closure(_) => (format!("closure.{n}"), Linkage::Local),
            Item::Poll(_) => (format!("poll.{n}"), Linkage::Local),
            _ => (format!("ftl.{n}"), Linkage::Local),
        };
        let s = self.m.declare(name, linkage);
        if let Item::Static(d) = i
            && self.c.r.defs[d as usize].attrs != 0
        {
            self.m.syms[s.idx()].section = self.attribute(d, "link_section").filter(|n| !n.is_empty());
        }
        if let Err((k, h)) = self.find_item(&i) {
            self.by_item[k] = (h, s);
        }
        self.items.push(i);
        s
    }
    /// The names of these functions with the modules that they are in. Those from earlier builds have them.
    pub fn names(&mut self, wanted: impl Iterator<Item = u32>) -> ftl_x64::Names {
        let (mut all, mut of) = (vec![], std::collections::HashMap::new());
        let mut known: std::collections::HashMap<(u32, &str), u32> = Default::default();
        for k in wanted.filter(|&k| !self.stayed.has(Sym(k))) {
            let (d, more) = match self.items[k as usize] {
                Item::Fn(d, _) | Item::Tracked(d, _) | Item::ForC(d, _) => (d, ""),
                Item::Closure(t) if let Kind::Closure(n, _) = self.c.t.kind(t) => (self.c.closures[n as usize].owner, "::{{closure}}"),
                Item::Drop(t) if let Kind::Adt(d, _) = self.c.t.kind(t) => (d, "::{{drop}}"),
                _ => continue,
            };
            let name = *known.entry((d, more)).or_insert_with(|| {
                all.push(self.c.path_name(d) + more);
                all.len() as u32 - 1
            });
            of.insert(k, name);
        }
        ftl_x64::Names { all, of }
    }
    /// The function of this program that a declaration in an `extern` block means.
    pub fn defined(&mut self, d: u32) -> Option<u32> {
        if !self.is_foreign(d) {
            return None;
        }
        let name = self.attribute(d, "link_name").filter(|n| !n.is_empty()).unwrap_or_else(|| self.name_of(d).to_string());
        self.definition(&name, d)
    }
    /// Notes that `d`, a declaration, stands for `f`.
    fn lend(&mut self, d: u32, f: u32) {
        let of = |d: u32| self.c.r.defs[d as usize].krate;
        if of(d) != of(f) && self.own.is_some_and(|own| of(f) >= own) {
            self.lent.insert(of(f));
        }
    }
    /// The function that a fixed name stands for, which `d` declares.
    fn definition(&mut self, name: &str, d: u32) -> Option<u32> {
        self.find_exported();
        let inner = match name {
            "__rust_alloc" => "__rdl_alloc",
            "__rust_dealloc" => "__rdl_dealloc",
            "__rust_realloc" => "__rdl_realloc",
            "__rust_alloc_zeroed" => "__rdl_alloc_zeroed",
            "__rust_alloc_error_handler" => "__rdl_alloc_error_handler",
            _ => name,
        };
        let own = inner.replace("__rdl_", "__rg_");
        if self.stays && ALLOCATOR.iter().any(|n| inner.strip_prefix("__rdl_") == Some(n)) {
            // The next build may have another one, so all go through that of the library, see `program`.
            return self.exported.get(inner).copied();
        }
        let f = self.exported.get(&own).or_else(|| self.exported.get(inner)).copied()?;
        self.lend(d, f);
        Some(f)
    }

    /// Whether what is made now is itself found out here, and not when the program runs.
    pub fn makes_data(&self) -> bool {
        matches!(self.making.last(), Some(Item::Static(_) | Item::Const(..) | Item::Anon(..) | Item::Promoted(..)))
    }
    /// Makes what a symbol stands for, if it is not made yet.
    pub fn make(&mut self, s: Sym) {
        if let Some(mut f) = self.make_new(s) {
            if self.prepares {
                ftl_opt::prepare(&mut f);
            }
            self.m.syms[s.idx()].def = Def::Func(f);
        }
    }
    /// Gives a function that was not made before as it is, and does all the rest.
    fn make_new(&mut self, s: Sym) -> Option<Box<Function>> {
        if !matches!(self.m.syms[s.idx()].def, Def::None) || matches!(self.m.syms[s.idx()].linkage, Linkage::Import | Linkage::ImportWeak) {
            return None;
        }
        let i = self.items[s.idx()].clone();
        self.making.push(i.clone());
        let def = match &i {
            Item::Static(_) | Item::Const(..) | Item::Anon(..) | Item::Promoted(..) => {
                self.evaluate(s, &i);
                self.making.pop();
                return None;
            }
            Item::Bytes(b) => Def::Data(Box::new(Data { bytes: b.to_vec(), align: 1, writable: false, tls: false, relocs: vec![] })),
            Item::Table(t, d) => Def::Data(Box::new(self.table(*t, *d))),
            Item::Foreign(_) | Item::Anonymous(_) => {
                self.making.pop();
                return None;
            }
            _ => Def::Func(Box::new(self.function(&i))),
        };
        self.making.pop();
        if !matches!(self.m.syms[s.idx()].def, Def::None) {
            return None;
        }
        if let Def::Func(f) = def {
            if self.verifies
                && let Err(e) = ftl_ir::verify(&f)
            {
                panic!("{}: {e}\n{f}", self.name(&i));
            }
            return Some(f);
        }
        self.m.syms[s.idx()].def = def;
        None
    }

    /// Makes everything that a program needs, starting from its `main`, and tells which symbols
    /// that are.
    pub fn program(&mut self, main: Option<u32>) -> Vec<bool> {
        // A library for other languages has none.
        let mut all: VecDeque<Sym> = main.map(|m| self.sym(Item::Main(m))).into_iter().collect();
        // What the library has already refers to its own allocator, which then becomes that of the program.
        let none = self.c.t.list(&[]);
        let had = std::mem::take(&mut self.has_allocator);
        for n in ALLOCATOR {
            let own = self.exported.get(&format!("__rg_{n}")).copied();
            let Some(&d) = self.exported.get(&format!("__rdl_{n}")) else { continue };
            let s = self.sym(Item::Fn(d, none));
            if self.stays && self.m.syms[s.idx()].section.is_none() {
                // The next build may have another one, so it is written again each time.
                self.m.syms[s.idx()].section = Some(".text".into());
            }
            if had || own.is_some() {
                self.stayed.leave(s);
                if let Some(c) = self.parts.code.get_mut(s.idx()) {
                    std::mem::forget(c.take());
                }
                let def = match own {
                    Some(own) => {
                        self.has_allocator = true;
                        let mut f = self.function(&Item::Fn(own, none));
                        if self.stays {
                            f.inline = ftl_ir::Inline::Never;
                        }
                        Def::Func(Box::new(f))
                    }
                    None => Def::None,
                };
                std::mem::forget(std::mem::replace(&mut self.m.syms[s.idx()].def, def));
                // Those that call it are ready, and nobody looks at what they refer to.
                all.push_back(s);
            }
        }
        // It has the rules of C.
        if let d @ 1.. = self.c.lang.eh_personality {
            let none = self.c.t.list(&[]);
            let s = self.sym(Item::ForC(d, none));
            self.m.personality = Some(s);
            all.push_back(s);
        }
        all.extend(self.give_names());
        self.starts = all.iter().copied().collect();
        self.reach(all)
    }
    /// What code in other languages can use by its name, and the statics with `#[used]`.
    fn give_names(&mut self) -> Vec<Sym> {
        let Some(own) = self.own else { return vec![] };
        let is_own = |l: &Self, d: u32| l.c.r.defs[d as usize].krate >= own && !l.is_gone(l.c.r.defs[d as usize].krate);
        let mut named: Vec<(String, u32)> = self.exported.iter().filter(|e| is_own(self, *e.1)).map(|e| (e.0.clone(), *e.1)).collect();
        named.sort();
        let mut all = vec![];
        for (name, d) in named {
            if self.attribute(d, "no_mangle").is_none() && self.attribute(d, "export_name").is_none() || self.c.identity(d).1 != 0 {
                continue;
            }
            let s = if self.c.r.defs[d as usize].kind == K::Static { Some(self.sym(Item::Static(d))) } else { self.pointer_sym(d, EMPTY) };
            let Some(s) = s else { continue };
            let x = &mut self.m.syms[s.idx()];
            if x.linkage != Linkage::Import {
                self.exports.push(name.clone());
                (x.name, x.linkage) = (name, Linkage::Export);
            }
            all.push(s);
        }
        for d in self.needed.clone() {
            if is_own(self, d) {
                all.push(self.sym(Item::Static(d)));
            }
        }
        all
    }
    /// The same for all functions of a crate that have no parameters for types.
    pub fn library(&mut self, krate: u32) -> Vec<bool> {
        let mut work = VecDeque::new();
        for d in self.c.r.roots[krate as usize]..self.c.r.defs.len() as u32 {
            if self.c.r.defs[d as usize].krate != krate || !self.has_body(d) {
                continue;
            }
            for p in self.c.tree(d).problems.clone() {
                let ast = self.c.r.ast(p.0);
                let at = ast.tokens.start[ast.nodes[p.1 as usize].tok as usize];
                println!("at {}: {}", self.c.r.s.locate(at), p.2);
            }
            if self.c.r.defs[d as usize].kind == K::Fn && self.c.identity(d).1 == 0 {
                let none = self.c.t.list(&[]);
                if let Some(s) = self.function_sym(d, none) {
                    work.push_back(s);
                }
            }
        }
        // Nothing here calls them, and still they are not to be left out.
        for s in &work {
            if self.m.syms[s.idx()].linkage == Linkage::Local {
                self.m.syms[s.idx()].linkage = Linkage::Export;
            }
        }
        self.reach(work)
    }
    fn reach(&mut self, start: VecDeque<Sym>) -> Vec<bool> {
        /// `None` stands for what the next function refers to that the helper finishes.
        type Next = Option<Sym>;
        let mut work: VecDeque<Next> = start.into_iter().map(Some).collect();
        // `FTL_PROGRESS=1` shows how far it is.
        let (progress, mut made) = (std::env::var_os("FTL_PROGRESS").is_some(), 0);
        // Those of the library stay as they are, as there is an image of them.
        let is_program = self.own.is_some();
        let (mut helper, mut may_help) = (None, is_program && self.prepares && ftl_ir::threads() > 1);
        let mut seen = vec![];
        while let Some(s) = work.pop_front() {
            let Some(s) = s else {
                let h: &mut Helper = helper.as_mut().expect("it was given something");
                let refs = h.next(|s, p| self.m.syms[s.idx()].def = Def::Packed(p));
                // They were to come before all others.
                refs.into_iter().rev().for_each(|s| work.push_front(Some(s)));
                continue;
            };
            if seen.len() <= s.idx() {
                seen.resize(self.items.len().max(s.idx() + 1), false);
            }
            if std::mem::replace(&mut seen[s.idx()], true) {
                continue;
            }
            if self.stayed.has(s) {
                // With all that it refers to.
                continue;
            }
            self.made.push(s.0);
            work.extend(self.assemble(s).into_iter().map(Some));
            made += 1;
            if progress && made % 100_000 == 0 {
                eprintln!("{made} made, {} symbols, {} waiting, {} MB", self.m.syms.len(), work.len(), ftl_alloc::resident() >> 20);
            }
            if may_help && made > ALONE {
                let in_const = self.in_const;
                helper = Helper::start(move |f| {
                    ftl_opt::prepare(f);
                    settle(f, in_const);
                    let mut refs = vec![];
                    refers_to(f, |s| refs.push(s));
                    refs
                });
                may_help = false;
            }
            let new = if helper.is_some() { self.make_new(s) } else { None };
            if new.is_none() {
                self.make(s);
            }
            // The next one uses the same variables again, and so the same types.
            self.c.clear();
            if is_program {
                self.drop_tree(s);
            }
            let made: Option<&Function> = match &self.m.syms[s.idx()].def {
                Def::Func(f) => Some(f),
                _ => new.as_deref(),
            };
            if let Some(f) = made
                && asks_in_const(f, self.in_const)
            {
                // Constants that come later may run it as well.
                self.interp.keep(s, f);
            }
            if let (Some(f), Some(h)) = (new, &mut helper) {
                h.add(s, f, |s, p| self.m.syms[s.idx()].def = Def::Packed(p));
                work.push_back(None);
                continue;
            }
            let mut add = |s| work.push_back(Some(s));
            match &mut self.m.syms[s.idx()].def {
                Def::Func(f) => {
                    settle(f, self.in_const);
                    refers_to(f, add);
                    if is_program {
                        let p = ftl_opt::pack(f);
                        self.m.syms[s.idx()].def = Def::Packed(Box::new(p));
                    }
                }
                Def::Packed(p) => p.refs().for_each(|r| add(r.0)),
                Def::Data(d) => d.relocs.iter().for_each(|r| add(r.sym)),
                Def::None | Def::Same(_) => {}
            }
        }
        if let Some(h) = helper {
            h.end();
        }
        seen.resize(self.m.syms.len(), false);
        seen
    }
    /// Forgets the typed body of what was just made if nothing will ask for it again: it has no
    /// parameters, is not put in place of calls, and has no closures, which are made later.
    fn drop_tree(&mut self, s: Sym) {
        let (Item::Fn(d, EMPTY) | Item::Tracked(d, EMPTY) | Item::Const(d, EMPTY) | Item::Static(d)) = self.items[s.idx()] else { return };
        if matches!(self.small.get(&d), Some(Some(_))) {
            return;
        }
        let Some(t) = self.c.trees.get(&d) else { return };
        if t.has_more() {
            return;
        }
        self.c.trees.remove(&d);
    }
    /// The module with only these symbols, and the sizes of the functions that are optimized.
    pub fn finish(&mut self, seen: &[bool]) -> (Module, Vec<Option<u32>>) {
        let mut m = std::mem::take(&mut self.m);
        self.end_panics(&mut m);
        let all: Vec<usize> = (0..m.syms.len()).filter(|&k| seen[k]).collect();
        self.merge_constants(&mut m, &all, &mut Default::default());
        for (k, s) in m.syms.iter_mut().enumerate() {
            // What only constants needed goes.
            if !seen[k] {
                // Not dropped, as most of it is in the library image.
                std::mem::forget(std::mem::replace(&mut s.def, Def::None));
                s.linkage = Linkage::Import;
            }
        }
        (m, std::mem::take(&mut self.stayed.sizes))
    }
    /// Without panics that unwind, one ends the program.
    fn end_panics(&mut self, m: &mut Module) {
        if !self.unwinds {
            // The library may be there already, made for panics that unwind.
            if let Ok(s) = self.find_item(&Item::Foreign("_Unwind_RaiseException".into())) {
                m.syms[s.idx()].name = "abort".into();
            }
        }
    }
    /// Equal constants become one, as `RawWaker`s are compared by the address of their table. These are the
    /// ones to look at, and `first` has others by what they are.
    fn merge_constants(&self, m: &mut Module, all: &[usize], first: &mut std::collections::HashMap<u128, Sym>) {
        let mut open: Vec<usize> = all
            .iter()
            .copied()
            .filter(|&k| matches!(self.items[k], Item::Const(..) | Item::Anon(..) | Item::Promoted(..) | Item::Bytes(_) | Item::Anonymous(_)))
            .filter(|&k| matches!(&m.syms[k].def, Def::Data(d) if !d.writable && !d.tls && !d.bytes.is_empty()) && m.syms[k].linkage == Linkage::Local)
            .collect();
        // Those that refer to others are the same once these are.
        loop {
            let mut same = vec![];
            for &k in &open {
                let Def::Data(d) = &m.syms[k].def else { unreachable!() };
                let to = *first.entry(d.key(|s| m.real(s))).or_insert(Sym(k as u32));
                if to.idx() != k {
                    same.push((k, to));
                }
            }
            if same.is_empty() {
                return;
            }
            for (k, to) in same {
                std::mem::forget(std::mem::replace(&mut m.syms[k].def, Def::Same(to)));
            }
            open.retain(|&k| !matches!(m.syms[k].def, Def::Same(_)));
        }
    }
    /// Adds what is there from earlier builds to the symbols that `program` has seen.
    pub fn complete(&self, seen: &mut [bool]) {
        let mut work: Vec<Sym> = (0..seen.len()).filter(|&k| seen[k]).map(|k| Sym(k as u32)).collect();
        while let Some(s) = work.pop() {
            if self.stayed.has(s) {
                work.extend(self.stayed.refs(s).iter().filter(|s| !std::mem::replace(&mut seen[s.idx()], true)));
            }
        }
    }
    /// Optimizes what a program needs and makes its code, so that all of it can stay for the builds to come.
    /// `finish_ready` goes on from there, and `stay` in the process that makes the image. In a small change to
    /// a large program, only what is new is looked at.
    pub fn make_ready(&mut self) -> Aside {
        let mut m = std::mem::take(&mut self.m);
        let mut new: Vec<usize> = std::mem::take(&mut self.made).into_iter().map(|k| k as usize).collect();
        new.sort_unstable();
        let mut equal = std::mem::take(&mut self.stayed.equal);
        self.merge_constants(&mut m, &new, &mut equal);
        self.stayed.equal = equal;
        let sizes = ftl_opt::optimize_some(&mut m, &new, &self.stayed.sizes);
        self.m = m;
        let mut aside = self.wanted();
        self.parts.code.resize_with(self.m.syms.len(), || None);
        let is_open = |k: &&u32| self.parts.code[**k as usize].is_none() && self.m.syms[**k as usize].def.is_function();
        let todo: Vec<usize> = aside.wanted.iter().chain(&aside.apart).filter(is_open).map(|&k| k as usize).collect();
        for (k, c) in todo.iter().zip(ftl_x64::compile_all(&self.m, &todo)) {
            self.parts.code[*k] = Some(Box::new(c));
        }
        (aside.new, aside.sizes) = (new, sizes);
        aside
    }
    /// What the program needs that is not in an object of an earlier build.
    fn wanted(&self) -> Aside {
        let mut out = Aside::default();
        let mut seen = vec![0u8; self.m.syms.len()];
        let mut work = self.starts.clone();
        work.extend(self.stayed.apart.iter().filter(|s| !self.crate_of(**s).is_some_and(|k| self.is_gone(k))));
        while let Some(s) = work.pop() {
            if std::mem::replace(&mut seen[s.idx()], 1) != 0 || self.parts.places.get(s.idx()).is_some_and(|p| p.is_known()) {
                continue;
            }
            let sym = &self.m.syms[s.idx()];
            if sym.def.is_function() || matches!(sym.def, Def::Data(_)) {
                if ftl_x64::is_apart(sym) { &mut out.apart } else { &mut out.wanted }.push(s.0);
                out.ready += self.stayed.sizes.get(s.idx()).is_some_and(|n| n.is_some()) as usize;
            }
            if self.asm.contains_key(&s) && !self.stayed.asm.contains(&s) {
                out.asm.insert(s);
            }
            if self.stayed.has(s) { work.extend(self.stayed.refs(s)) } else { self.refs_of(s, |s| work.push(s)) }
        }
        out.wanted.sort_unstable();
        out.apart.sort_unstable();
        out
    }
    /// The crate that has the definition behind a symbol, if there is one.
    fn crate_of(&self, s: Sym) -> Option<u32> {
        match self.items[s.idx()] {
            Item::Fn(d, _) | Item::Tracked(d, _) | Item::ForC(d, _) | Item::Constructor(d, _) | Item::ByPointer(d, _) => Some(d),
            Item::Virtual(d, _) | Item::Const(d, _) | Item::Anon(d, _) | Item::Promoted(d, ..) => Some(d),
            Item::Static(d) | Item::Address(d) | Item::Main(d) => Some(d),
            _ => None,
        }
        .map(|d| self.c.r.defs[d as usize].krate)
    }
    /// What the definition of a symbol refers to.
    fn refs_of(&self, s: Sym, mut add: impl FnMut(Sym)) {
        match &self.m.syms[s.idx()].def {
            Def::Func(f) => refers_to(f, &mut add),
            Def::Packed(p) => p.refs().for_each(|r| add(r.0)),
            Def::Data(d) => d.relocs.iter().for_each(|r| add(r.sym)),
            Def::Same(s) => add(*s),
            Def::None => {}
        }
        if let Some(p) = self.asm.get(&s) {
            p.syms.iter().for_each(|&s| add(s));
        }
    }
    /// The module, of which only what `Aside` tells is part of the program.
    pub fn finish_ready(&mut self) -> Module {
        let mut m = std::mem::take(&mut self.m);
        self.end_panics(&mut m);
        m
    }
    /// After `make_ready`: from now on all of that is there for other builds. An object with this name has the
    /// symbols in `places`.
    pub fn stay(&mut self, aside: Aside, object: Option<String>, places: &[(u32, ftl_x64::Place)]) {
        let names = self.names(aside.new.iter().map(|&k| k as u32));
        for k in aside.new {
            let s = Sym(k as u32);
            let mut refs = vec![];
            self.refs_of(s, |s| refs.push(s));
            self.stayed.add(s, aside.sizes[k], refs.into_iter());
            let sym = &mut self.m.syms[k];
            if let Some(&n) = names.of.get(&s.0)
                && sym.linkage == Linkage::Local
            {
                sym.name = names.all[n as usize].clone();
            }
        }
        self.stayed.asm.extend(aside.asm);
        self.stayed.apart.extend(aside.apart.into_iter().map(Sym));
        self.stayed.apart.sort_unstable_by_key(|s| s.0);
        self.stayed.apart.dedup();
        self.parts.objects.extend(object);
        self.parts.places.resize(self.m.syms.len(), Default::default());
        for &(k, p) in places {
            self.parts.places[k as usize] = p;
            self.parts.code[k as usize] = None;
        }
        self.exports.clear();
        self.starts.clear();
    }
    /// For a build that goes on from an earlier one, before its crates are taken in: these are not part of it.
    pub fn go_on_without(&mut self, gone: Vec<bool>) {
        self.gone = gone;
        let r = &self.c.r;
        self.exported.retain(|_, d| self.gone.get(r.defs[*d as usize].krate as usize) != Some(&true));
    }
    pub fn is_gone(&self, krate: u32) -> bool {
        self.gone.get(krate as usize) == Some(&true)
    }
    /// Optimizes the functions made so far and keeps them for `program`s to come.
    pub fn prepare(&mut self) {
        // Some were made only to evaluate constants. All that these refer to has to be there, too.
        let all = (0..self.m.syms.len()).filter(|&k| self.m.syms[k].def.is_function()).map(|k| Sym(k as u32)).collect();
        let seen = self.reach(all);
        self.own = Some(self.c.r.s.crates.len() as u32);
        self.made.clear();
        let new: Vec<usize> = (0..seen.len()).filter(|&k| seen[k]).collect();
        for &k in &new {
            if let Def::Func(f) = &self.m.syms[k].def {
                self.stayed.raw.insert(k as u32, Box::new(ftl_opt::pack(f)));
            }
        }
        let sizes = ftl_opt::optimize_library(&mut self.m);
        self.parts.code.resize_with(self.m.syms.len(), || None);
        for &k in &new {
            if let Def::Func(f) = &self.m.syms[k].def {
                self.parts.code[k] = Some(Box::new(ftl_x64::compile_function(&self.m, f)));
            }
        }
        for &k in &new {
            if let Def::Func(f) = &self.m.syms[k].def {
                self.m.syms[k].def = Def::Packed(Box::new(ftl_opt::pack(f)));
            }
        }
        self.stay(Aside { new, sizes, ..Aside::default() }, None, &[]);
    }
    /// Forgets all functions that are optimized, for a program without any.
    pub fn start_over(&mut self) {
        for k in 0..self.stayed.spans.len() {
            self.stayed.leave(Sym(k as u32));
            if self.m.syms[k].def.is_function() {
                self.m.syms[k].def = Def::None;
            }
        }
        self.parts.code.clear();
    }
    /// The value of a constant or static that is made.
    pub fn data(&self, s: Sym) -> Option<&Data> {
        match &self.m.syms[self.m.real(s).idx()].def {
            Def::Data(d) => Some(d),
            _ => None,
        }
    }
    /// A function as it was before it was optimized, if that happened in an earlier build.
    fn as_made(&mut self, s: Sym) -> Option<Function> {
        if !self.stayed.has(s) || self.stayed.sizes[s.idx()].is_none() && !matches!(self.m.syms[s.idx()].def, Def::Same(_)) {
            return None;
        }
        if let Some(p) = self.stayed.raw.get(&s.0) {
            return Some(p.unpack());
        }
        let i = self.items[s.idx()].clone();
        self.making.push(i.clone());
        let mut f = self.function(&i);
        self.making.pop();
        ftl_opt::prepare(&mut f);
        Some(f)
    }
}

fn refers_to(f: &Function, mut add: impl FnMut(Sym)) {
    for &v in f.blocks.iter().flatten() {
        if let Op::SymAddr(s) | Op::TlsAddr(s) | Op::Call { callee: Callee::Sym(s), .. } = &f.insts[v.idx()].op {
            add(*s);
        }
    }
}

/// Whether a function is not the same for constants.
fn asks_in_const(f: &Function, in_const: Sym) -> bool {
    f.insts.iter().any(|i| matches!(i.op, Op::Call { callee: Callee::Sym(s), .. } if s == in_const))
}
/// Takes the branches for code that runs in the program.
fn settle(f: &mut Function, in_const: Sym) {
    let mut any = false;
    for k in 0..f.insts.len() {
        if matches!(f.insts[k].op, Op::Call { callee: Callee::Sym(s), .. } if s == in_const) {
            f.insts[k].op = Op::Const(0);
            any = true;
        }
    }
    if any {
        for b in 0..f.blocks.len() {
            let Some(&end) = f.blocks[b].last() else { continue };
            let Op::CondBr { cond, t, f: e } = f.inst(end).op else { continue };
            let Op::Const(c) = f.inst(cond).op else { continue };
            let (to, not) = if c != 0 { (t, e) } else { (e, t) };
            f.insts[end.idx()].op = Op::Br(to);
            for k in 0..if to == not { 0 } else { f.blocks[not.idx()].len() } {
                let v = f.blocks[not.idx()][k];
                let Op::Phi(inputs) = &mut f.insts[v.idx()].op else { break };
                inputs.retain(|i| i.0.idx() != b);
            }
        }
    }
    f.prune();
}

impl Low<'_> {
    /// Gives back the memory of large tables. This cannot be used after it.
    pub fn give_back(&mut self) {
        self.c.give_back();
        (self.by_item, self.monos, self.layouts, self.targets) = Default::default();
        // Not dropped one by one: nearly all of them have nothing to give back.
        let items = std::mem::take(&mut self.items);
        items.into_iter().filter(|i| matches!(i, Item::Bytes(_))).for_each(std::mem::forget);
    }
    /// What takes how much memory, for `FTL_PROGRESS`.
    pub fn weights(&self) -> Vec<(&'static str, usize)> {
        use ftl_alloc::{of_map, of_vec};
        let mut out = self.c.weights();
        let (mut plain, mut packed, mut data, mut names) = (0, 0, 0, 0);
        for s in &self.m.syms {
            names += s.name.capacity();
            match &s.def {
                Def::Func(f) => plain += of_vec(&f.insts) + of_vec(&f.blocks) + f.blocks.iter().map(of_vec).sum::<usize>(),
                Def::Packed(p) => packed += p.weight(),
                Def::Data(d) => data += of_vec(&d.bytes) + of_vec(&d.relocs),
                Def::None | Def::Same(_) => {}
            }
        }
        out.extend([
            ("symbols", of_vec(&self.m.syms) + of_vec(&self.items) + of_vec(&self.by_item) + of_map(&self.syms)),
            ("names of symbols", names),
            ("functions", plain),
            ("packed functions", packed),
            ("data", data),
            ("types with arguments put in", of_map(&self.monos)),
            ("layouts", of_map(&self.layouts) + self.shapes.iter().map(|l| size_of::<layout::Layout>() + of_vec(&l.fields)).sum::<usize>()),
            ("what calls go to", of_map(&self.targets) + of_map(&self.drops)),
            (
                "machine code",
                of_vec(&self.parts.code)
                    + self
                        .parts
                        .code
                        .iter()
                        .flatten()
                        .map(|c| size_of::<ftl_x64::Code>() + of_vec(&c.bytes) + of_vec(&c.relocs) + of_vec(&c.pads) + of_vec(&c.saved))
                        .sum::<usize>(),
            ),
            ("what refers to what", of_vec(&self.stayed.spans) + of_vec(&self.parts.places) + of_vec(&self.stayed.refs) + of_vec(&self.stayed.sizes)),
        ]);
        out
    }
}

impl Low<'_> {
    pub fn counts(&mut self) {
        let t = &self.c.t;
        t.counts();
        let e = |what: &str, n: usize, cap: usize, one: usize| eprintln!("{what}: {n} of {cap}, {one} bytes each, {} MB used", (n * one) >> 20);
        e("symbols", self.m.syms.len(), self.m.syms.capacity(), size_of::<ftl_ir::Symbol>());
        e("items", self.items.len(), self.items.capacity(), size_of::<Item>());
        e("symbols by item", self.items.len(), self.by_item.len(), 8);
        e("monos", self.monos.len(), self.monos.capacity(), 17);
        e("layouts", self.layouts.len(), self.layouts.capacity(), 17);
        e("different ones", self.shapes.len(), self.shapes.capacity(), 25 + size_of::<layout::Layout>());
        e("targets", self.targets.len(), self.targets.capacity(), size_of::<((u32, List), Target)>() + 1);
        let mut sorts = [[0usize; 2]; 4];
        let all: Vec<u32> = self.c.trees.keys().copied().collect();
        let fixed: std::collections::HashSet<u32> = all.into_iter().filter(|&d| self.c.generics(d).identity.is_empty()).collect();
        let s = &self.c.r.s;
        let (mut a, mut b) = ([0; 4], [0; 4]);
        let mut big = vec![];
        for x in &s.asts {
            let l = [x.tokens.kind.len(), x.tokens.from.len(), x.nodes.len(), x.extra.len()];
            let c = [x.tokens.kind.capacity(), x.tokens.from.capacity(), x.nodes.capacity(), x.extra.capacity()];
            (0..4).for_each(|k| (a[k], b[k]) = (a[k] + l[k], b[k] + c[k]));
            big.push(l[0] * 9 + l[1] * 4 + l[2] * 16 + l[3] * 4);
        }
        eprintln!("{} asts: tokens, origins, nodes, extra: {a:?} of {b:?}", s.asts.len());
        let (mut bodies, mut used) = ([0usize; 2], [0usize; 2]);
        for (d, def) in self.c.r.defs.iter().enumerate() {
            if def.kind != K::Fn || !self.has_body(d as u32) {
                continue;
            }
            let ast = self.c.r.ast(def.ast);
            let l = ast.list(ast.nodes[def.node as usize].a);
            let from = ast.nodes[l[4] as usize].tok as usize;
            let n = if ast.tokens.kind[from] == b'{' { ast.tokens.data[from] as usize - from } else { 0 };
            let to = if self.c.trees.contains_key(&(d as u32)) { &mut used } else { &mut bodies };
            to[0] += 1;
            to[1] += n;
        }
        for (&d, t) in &self.c.trees {
            let fixed = fixed.contains(&d);
            let w = size_of_val(&t.exprs[..]) + t.exprs.iter().map(|e| e.e.weight()).sum::<usize>() + size_of_val(&t.pats[..]);
            let k = 2 * fixed as usize + t.has_more() as usize;
            sorts[k][0] += 1;
            sorts[k][1] += w;
        }
        eprintln!("typed bodies: generic {:?}, with closures {:?}; others {:?}, with closures {:?}", sorts[0], sorts[1], sorts[2], sorts[3]);
        eprintln!("bodies with their tokens: {used:?} are used and {bodies:?} are not");
        let files = s.files.len();
        eprintln!("{files} files; text {} of {}", s.text.len(), s.text.capacity());
        for (k, c) in s.crates.iter().enumerate() {
            let n: usize = c.asts.clone().map(|a| big[a as usize]).sum();
            if n >> 20 > 20 {
                eprintln!("crate {k} {}: {} MB in {} trees", c.unit.name, n >> 20, c.asts.len());
            }
        }
    }
}
