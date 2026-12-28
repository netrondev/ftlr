//! Finds what each path means, for all crates of a program in one process.
//!
//! Nothing is resolved before it is needed: an import is followed when a name that it could give is
//! looked up, and bodies are resolved one by one.
//!
//! Known gaps: the operands of `asm!` and `builtin # ..`, labels, and the hygiene of items that
//! `macro` (not `macro_rules!`) defines.

mod walk;

use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};
use std::rc::Rc;

use ftl_expand::Session;
use ftl_syntax::lex::kw;
use ftl_syntax::{Ast, Kind};

#[derive(Default, Clone, Copy)]
pub struct Fx(u64);
impl Hasher for Fx {
    fn write(&mut self, bytes: &[u8]) {
        let (words, rest) = bytes.as_chunks::<8>();
        words.iter().for_each(|w| self.write_u64(u64::from_le_bytes(*w)));
        rest.iter().for_each(|&b| self.write_u32(b as u32));
    }
    fn write_u8(&mut self, x: u8) {
        self.write_u64(x as u64);
    }
    fn write_usize(&mut self, x: usize) {
        self.write_u64(x as u64);
    }
    fn write_isize(&mut self, x: isize) {
        self.write_u64(x as u64);
    }
    fn write_u32(&mut self, x: u32) {
        self.write_u64(x as u64);
    }
    fn write_u64(&mut self, x: u64) {
        self.0 = (self.0.rotate_left(5) ^ x).wrapping_mul(0x517c_c1b7_2722_0a95);
    }
    fn finish(&self) -> u64 {
        self.0.rotate_left(26)
    }
}
pub type Map<K, V> = HashMap<K, V, BuildHasherDefault<Fx>>;

/// Namespaces, as bits.
pub const TYPE: u8 = 1;
pub const VALUE: u8 = 2;
/// In place of the scope in which something is visible.
const NOWHERE: u32 = u32::MAX;
pub const MACRO: u8 = 4;

/// The meaning of a path: what it leads to, and how many segments at its end are left for type
/// checking, as in `Vec::new`.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub struct Res(u32);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum To {
    None,
    Def(u32),
    /// A built-in type, as an index into `PRIMITIVES`.
    Primitive(u32),
    /// `Self` in the item with this number.
    SelfType(u32),
    /// A generic parameter.
    Param(u32),
    Local(u32),
    /// `<T>::name`
    Type,
}

impl Res {
    pub const NONE: Res = Res(0);
    pub fn new(to: To, rest: usize) -> Res {
        let (tag, n) = match to {
            To::None => (0, 0),
            To::Def(n) => (1, n),
            To::Primitive(n) => (2, n),
            To::SelfType(n) => (3, n),
            To::Param(n) => (4, n),
            To::Local(n) => (5, n),
            To::Type => (6, 0),
        };
        Res(tag << 29 | (rest.min(7) as u32) << 26 | n)
    }
    pub fn rest(self) -> usize {
        (self.0 >> 26 & 7) as usize
    }
    pub fn to(self) -> To {
        let n = self.0 & ((1 << 26) - 1);
        [To::None, To::Def(n), To::Primitive(n), To::SelfType(n), To::Param(n), To::Local(n), To::Type][(self.0 >> 29) as usize]
    }
}

pub const PRIMITIVES: [&str; 20] =
    ["bool", "char", "str", "i8", "i16", "i32", "i64", "i128", "isize", "u8", "u16", "u32", "u64", "u128", "usize", "f16", "f32", "f64", "f128", "never"];

#[derive(Clone, Copy, Debug)]
pub struct Def {
    /// The kind of its node; `File` for a crate.
    pub kind: Kind,
    pub krate: u32,
    /// The definition that it is in.
    pub parent: u32,
    pub ast: u32,
    pub node: u32,
    pub name: u32,
    /// For modules, enums and traits.
    pub scope: u32,
    /// [attributes], in the same tree.
    pub attrs: u32,
    /// The scope that it is written in.
    pub within: u32,
}

/// A set of names: of a module, enum, trait, or block with items.
struct Scope {
    /// 0 for a crate's root.
    parent: u32,
    /// The module that this is or is in.
    module: u32,
    krate: u32,
    globs: Vec<u32>,
    /// Bindings, and imports with `as _`.
    own: Vec<u32>,
    hidden: Vec<u32>,
}

/// Something with a name in a scope; those with the same name form a list.
#[derive(Clone, Copy)]
struct Binding {
    what: What,
    spaces: u8,
    /// The scope that can see it, or 0 for all.
    vis: u32,
    next: u32,
}
#[derive(Clone, Copy)]
enum What {
    Def(u32),
    Import(u32),
}

/// `use` of one name, or of all with `*`.
struct Import {
    scope: u32,
    vis: u32,
    /// Part of `Resolver::segments`.
    path: (u32, u32),
    /// Starts with `::`.
    global: bool,
    ast: u32,
    tok: u32,
    /// Namespaces that are done, and those being looked at.
    done: u8,
    busy: u8,
    found: [Res; 3],
}

/// An answer that depends on a question that is still open.
enum Unsure {
    Member((u32, u32, u8)),
    Import(u32, u8),
}

/// A trait, the scope that sees it, and its name there.
type Visible = (u32, u32, u32);

pub struct Resolver<'a> {
    pub s: &'a Session,
    pub defs: Vec<Def>,
    /// The definition of each crate's root.
    pub roots: Vec<u32>,
    /// The definitions in each `extern` block, and whether they follow the rules of C.
    pub extern_blocks: Vec<(u32, u32, bool)>,
    scopes: Vec<Scope>,
    /// The definition that each scope belongs to.
    module_def: Vec<u32>,
    names: Map<(u32, u32), u32>,
    bindings: Vec<Binding>,
    imports: Vec<Import>,
    segments: Vec<u32>,
    /// What globs give, once known.
    cache: Map<(u32, u32, u8), Res>,
    /// Traits by scope: those with a name there, and all that are visible.
    traits: Map<u32, Rc<Vec<Visible>>>,
    visible: Map<u32, Rc<Vec<u32>>>,
    /// Set when an answer depends on an import that is being looked at.
    cycle: bool,
    unsure: Vec<Unsure>,
    /// The questions to globs that are being answered, and how many imports are.
    asked: Vec<(u32, u32, u8)>,
    open: u32,
    /// Crates by name, and preludes.
    externs: Vec<Vec<(u32, u32)>>,
    preludes: Vec<u32>,
    primitives: Map<u32, u32>,
    /// What `$crate` became, by crate.
    dollar: Map<u32, u32>,
    /// The scope around each macro, by its tree and bracket.
    around: Map<(u32, u32), u32>,
    /// Where the nodes of each tree start in `res`.
    pub base: Vec<usize>,
    res: Vec<Res>,
    /// The tree and token of each local and generic parameter, by number.
    pub locals: Vec<(u32, u32)>,
    /// Names in format strings: the call, the name and its meaning.
    pub captures: Vec<(u32, u32, u32, Res)>,
    pub errors: Vec<String>,
    /// Bodies' blocks with items: the scope of each.
    pub blocks: Map<(u32, u32), u32>,
    /// The impl, trait or type around a block that has items, by the block's definition.
    pub outer: Map<u32, u32>,
    /// The function or other item whose body such a block is in.
    pub body_of: Map<u32, u32>,
    /// Paths that were looked up.
    pub paths: usize,
    ribs: Vec<walk::Rib>,
    /// The scope around what is being walked, and the item that `Self` stands for.
    scope: u32,
    this: u32,
    /// The item that is walked.
    body: u32,
}

impl<'a> Resolver<'a> {
    /// Collects the items of all crates.
    pub fn new(s: &'a Session) -> Self {
        let none = Scope { parent: 0, module: 0, krate: 0, globs: vec![], own: vec![], hidden: vec![] };
        let def = Def { kind: Kind::None, krate: 0, parent: 0, ast: 0, node: 0, name: 0, scope: 0, attrs: 0, within: 0 };
        let mut r = Resolver {
            s,
            defs: vec![def],
            roots: vec![],
            extern_blocks: vec![],
            scopes: vec![none],
            module_def: vec![0],
            names: Map::default(),
            bindings: vec![Binding { what: What::Def(0), spaces: 0, vis: 0, next: 0 }],
            imports: vec![],
            segments: vec![],
            cache: Map::default(),
            traits: Map::default(),
            visible: Map::default(),
            cycle: false,
            unsure: vec![],
            asked: vec![],
            open: 0,
            externs: vec![],
            preludes: vec![],
            primitives: Map::default(),
            dollar: Map::default(),
            around: Map::default(),
            base: vec![],
            res: vec![],
            locals: vec![(0, 0)],
            captures: vec![],
            errors: vec![],
            blocks: Map::default(),
            outer: Map::default(),
            body_of: Map::default(),
            paths: 0,
            ribs: vec![],
            scope: 0,
            this: 0,
            body: 0,
        };
        r.extend();
        r
    }
    /// Makes room for more: one `part`th of what there is.
    pub fn reserve(&mut self, part: usize) {
        self.defs.reserve(self.defs.len() / part);
        self.scopes.reserve(self.scopes.len() / part);
        self.module_def.reserve(self.module_def.len() / part);
        self.names.reserve(self.names.len() / part);
        self.bindings.reserve(self.bindings.len() / part);
        self.imports.reserve(self.imports.len() / part);
        self.segments.reserve(self.segments.len() / part);
        self.cache.reserve(self.cache.len() / part);
        self.base.reserve(self.base.len() / part);
        self.res.reserve(self.res.len() / part);
        self.locals.reserve(self.locals.len() / part);
        self.captures.reserve(self.captures.len() / part);
        self.blocks.reserve(self.blocks.len() / part);
        self.around.reserve(self.around.len() / part);
    }
    /// Collects the items of the crates that the session has since the last time, or since `new`.
    pub fn extend(&mut self) {
        let s = self.s;
        let r = self;
        let from = r.roots.len();
        let mut n = r.res.len();
        for a in &s.asts[r.base.len()..] {
            r.base.push(n);
            n += a.nodes.len();
        }
        r.res.resize(n, Res::NONE);
        r.externs.resize(s.crates.len(), vec![]);
        r.preludes.resize(s.crates.len(), 0);
        for (k, p) in PRIMITIVES.iter().enumerate().take(19) {
            if let Some(n) = s.names.find(p.as_bytes()) {
                r.primitives.insert(n, k as u32);
            }
        }
        for (k, c) in s.crates.iter().enumerate().skip(from) {
            r.dollar.insert(c.itself, k as u32);
            let scope = r.new_scope(0, k as u32, true);
            let root = r.define(Def { kind: Kind::File, krate: k as u32, parent: 0, ast: c.root, node: 0, name: 0, scope, attrs: 0, within: scope });
            r.roots.push(root);
            for (name, d) in &c.unit.deps {
                if let Some(name) = s.names.find(name.as_bytes()) {
                    r.externs[k].push((name, r.roots[*d]));
                }
            }
            r.collect_tree(c.root, scope, root);
        }
        for k in from..s.crates.len() {
            r.preludes[k] = r.prelude(k);
        }
    }

    pub fn at(&self, ast: u32, node: u32) -> Res {
        self.res[self.base[ast as usize] + node as usize]
    }
    fn set(&mut self, ast: u32, node: u32, r: Res) {
        self.res[self.base[ast as usize] + node as usize] = r;
    }
    pub fn ast(&self, a: u32) -> &'a Ast {
        &self.s.asts[a as usize]
    }

    fn prelude(&mut self, k: usize) -> u32 {
        let c = &self.s.crates[k];
        let no_std = self.s.has_attribute(k, "no_std");
        let from = if no_std && c.unit.name != "std" { "core" } else { "std" };
        let Some(lib) = self.s.crates.iter().position(|c| c.unit.name == from) else { return 0 };
        let mut at = self.defs[self.roots[lib] as usize].scope;
        for name in ["prelude".to_string(), format!("rust_{}", c.unit.edition)] {
            let Some(name) = self.s.names.find(name.as_bytes()) else { return 0 };
            match self.member(at, name, TYPE, 0).to() {
                To::Def(d) => at = self.defs[d as usize].scope,
                _ => return 0,
            }
        }
        at
    }

    // Collecting.

    fn new_scope(&mut self, parent: u32, krate: u32, module: bool) -> u32 {
        let k = self.scopes.len() as u32;
        let of = if module { k } else { self.scopes[parent as usize].module };
        self.scopes.push(Scope { parent, module: of, krate, globs: vec![], own: vec![], hidden: vec![] });
        self.module_def.push(0);
        k
    }
    /// The names of the modules around a scope, from the inside.
    pub fn modules(&self, scope: u32) -> Vec<&'a str> {
        let (mut at, mut names) = (self.scopes[scope as usize].module, vec![]);
        while at != 0 {
            let d = &self.defs[self.module_def[at as usize] as usize];
            if d.kind != Kind::Mod {
                break;
            }
            names.push(self.s.names.get(d.name).trim_start_matches("r#"));
            at = self.scopes[self.scopes[at as usize].parent as usize].module;
        }
        names
    }
    fn define(&mut self, d: Def) -> u32 {
        let k = self.defs.len() as u32;
        if d.scope != 0 {
            self.module_def[d.scope as usize] = k;
        }
        self.defs.push(d);
        k
    }
    fn bind(&mut self, scope: u32, name: u32, spaces: u8, vis: u32, what: What) {
        let k = self.bindings.len() as u32;
        let next = self.names.insert((scope, name), k).unwrap_or(0);
        self.bindings.push(Binding { what, spaces, vis, next });
        if spaces & TYPE != 0 {
            self.scopes[scope as usize].own.push(k);
        }
    }
    /// The scope that sees something with this visibility, or 0 for all.
    fn vis(&self, a: &Ast, vis: u32, scope: u32) -> u32 {
        let module = self.scopes[scope as usize].module;
        if vis == 0 {
            return module;
        }
        let at = a.nodes[vis as usize].a as usize;
        if at == 0 {
            return 0;
        }
        let mut top = module;
        match a.tokens.data[at + 1] {
            kw::self_ => module,
            kw::super_ => self.up(module),
            // `pub(in path)` counts as `pub(crate)`.
            _ => {
                while self.scopes[top as usize].parent != 0 {
                    top = self.scopes[top as usize].parent;
                }
                top
            }
        }
    }
    /// Whether a member of an impl or struct with this visibility can be named in a scope.
    pub fn can_see(&self, a: u32, vis: u32, around: u32, from: u32) -> bool {
        let v = self.vis(self.ast(a), vis, around);
        let mut at = self.scopes[from as usize].module;
        while at != v && v != 0 {
            match self.scopes[at as usize].parent {
                0 => return false,
                p => at = self.scopes[p as usize].module,
            }
        }
        true
    }
    /// The module around a module.
    fn up(&self, module: u32) -> u32 {
        match self.scopes[module as usize].parent {
            0 => module,
            p => self.scopes[p as usize].module,
        }
    }
    /// The thing inside its attributes, unless `cfg` removed it.
    pub fn strip(&self, a: u32, x: u32) -> Option<u32> {
        let ast = self.ast(a);
        let mut x = x;
        while ast.nodes[x as usize].kind == Kind::With {
            let n = ast.nodes[x as usize];
            if let Some(&first) = ast.list(n.a).first()
                && self.s.is_dead(a, ast.nodes[first as usize].tok)
            {
                return None;
            }
            x = n.b;
        }
        // What a macro got as `$x:expr` keeps its attributes.
        let n = ast.nodes[x as usize];
        if n.kind == Kind::Paren && ast.tokens.kind[n.tok as usize] == ftl_syntax::lex::GROUP && ast.nodes[n.a as usize].kind == Kind::With {
            return self.strip(a, n.a);
        }
        // `[one!(), two!()]`, where a macro gives an expression that `cfg` removes.
        if n.kind == Kind::MacroCall
            && let Some(&c) = self.s.inside.get(&(a, x))
            && self.s.read_as[c as usize] == ftl_syntax::As::Expr
            && self.strip(c, self.ast(c).root).is_none()
        {
            return None;
        }
        Some(x)
    }
    /// The items of a file or of a macro's result.
    fn collect_tree(&mut self, a: u32, scope: u32, parent: u32) {
        let ast = self.ast(a);
        if let Some(root) = self.strip(a, ast.root) {
            self.collect(a, ast.nodes[root as usize].a, scope, parent);
        }
    }
    /// `scope` is 0 for the items of an `impl`, which have no names of their own.
    fn collect(&mut self, a: u32, list: u32, scope: u32, parent: u32) {
        for &x in self.ast(a).list(list) {
            let attrs = self.attrs(a, x);
            if let Some(x) = self.strip(a, x) {
                self.collect_item(a, x, attrs, scope, parent);
            }
        }
    }
    /// The attributes in front of a thing.
    fn attrs(&self, a: u32, x: u32) -> u32 {
        let n = self.ast(a).nodes[x as usize];
        if n.kind == Kind::With { n.a } else { 0 }
    }
    fn collect_item(&mut self, a: u32, x: u32, attrs: u32, scope: u32, parent: u32) {
        let ast = self.ast(a);
        let within = if scope != 0 { scope } else { self.defs[parent as usize].within };
        let n = ast.nodes[x as usize];
        let l = |k: usize| ast.list(n.a)[k];
        let krate = self.defs[parent as usize].krate;
        let mut def = Def { kind: n.kind, krate, parent, ast: a, node: x, name: ast.tokens.data[n.tok as usize], scope: 0, attrs, within };
        let inside_trait = self.defs[parent as usize].kind == Kind::Trait;
        let see = |r: &Self, v: u32| if inside_trait { 0 } else { r.vis(ast, v, scope) };
        let spaces = match n.kind {
            Kind::Fn | Kind::Const | Kind::Static => VALUE,
            Kind::TypeAlias | Kind::Union | Kind::Mod | Kind::Enum | Kind::Trait => TYPE,
            Kind::Struct if ast.nodes[l(2) as usize].kind == Kind::Fields => TYPE,
            Kind::Struct => TYPE | VALUE,
            Kind::MacroDef => MACRO,
            Kind::Impl => 0,
            Kind::ExternBlock => {
                let from = self.defs.len() as u32;
                let rust = n.b != 0 && ftl_expand::rules::text_of(&self.s.text, ast.tokens.start[n.b as usize]).starts_with("\"Rust");
                self.collect(a, n.a, scope, parent);
                self.extern_blocks.push((from, self.defs.len() as u32, !rust));
                return;
            }
            Kind::Use => {
                let vis = see(self, l(0));
                return self.collect_use(a, l(1), scope, vis, &mut vec![], false);
            }
            Kind::ExternCrate => {
                let root = if def.name == kw::self_ {
                    self.roots[krate as usize]
                } else {
                    let given = self.externs[krate as usize].iter().find(|e| e.0 == def.name).map(|e| e.1);
                    // `#![feature(rustc_private)] extern crate libc;` is the one that the library uses.
                    let Some(d) = given.or_else(|| self.of_the_library(def.name)) else {
                        return self.error(a, n.tok, "unknown crate");
                    };
                    d
                };
                let name = if l(1) != 0 { ast.tokens.data[l(1) as usize] } else { def.name };
                if self.scopes[scope as usize].parent == 0 {
                    // `extern crate other as alloc;` comes before the `alloc` that the crate was given.
                    self.externs[krate as usize].insert(0, (name, root));
                }
                let vis = see(self, l(0));
                return self.bind(scope, name, TYPE, vis, What::Def(root));
            }
            Kind::MacroCall => {
                if let Some(&b) = self.s.inside.get(&(a, x)) {
                    self.collect_tree(b, scope, parent);
                }
                return;
            }
            _ => return,
        };
        if n.kind == Kind::MacroDef {
            self.around.insert((a, n.b), scope);
        }
        if matches!(n.kind, Kind::Mod | Kind::Enum | Kind::Trait) {
            def.scope = self.new_scope(scope, krate, n.kind == Kind::Mod);
        }
        let d = self.define(def);
        self.set(a, x, Res::new(To::Def(d), 0));
        if scope != 0 && spaces != 0 && def.name != kw::underscore_ {
            let vis = see(self, if n.kind == Kind::MacroDef { n.a } else { l(0) });
            let body = if n.kind == Kind::Struct { l(2) } else { 0 };
            if body != 0 && ast.nodes[body as usize].kind == Kind::Tuple {
                // As a function it is as private as its most private field.
                let mut least = vis;
                for &f in ast.list(ast.nodes[body as usize].a) {
                    let f = self.strip(a, f).unwrap_or(f);
                    if ast.nodes[f as usize].kind == Kind::Field {
                        let v = see(self, ast.nodes[f as usize].a);
                        if v != least && self.sees(v, least) {
                            least = v;
                        }
                    }
                }
                self.bind(scope, def.name, spaces & !VALUE, vis, What::Def(d));
                self.bind(scope, def.name, spaces & VALUE, least, What::Def(d));
            } else {
                self.bind(scope, def.name, spaces, vis, What::Def(d));
            }
        }
        match n.kind {
            Kind::Mod if l(1) != 0 => self.collect(a, l(1), def.scope, d),
            Kind::Mod => {
                if let Some(&b) = self.s.inside.get(&(a, x)) {
                    self.collect_tree(b, def.scope, d);
                }
            }
            Kind::Trait => self.collect(a, l(3), def.scope, d),
            Kind::Impl => self.collect(a, l(3), 0, d),
            Kind::Enum => {
                for &v in ast.list(l(2)) {
                    let attrs = self.attrs(a, v);
                    let Some(v) = self.strip(a, v) else { continue };
                    let name = ast.tokens.data[ast.nodes[v as usize].tok as usize];
                    let e = self.define(Def { kind: Kind::Variant, krate, parent: d, ast: a, node: v, name, scope: 0, attrs, within });
                    self.set(a, v, Res::new(To::Def(e), 0));
                    self.bind(def.scope, name, TYPE | VALUE, 0, What::Def(e));
                }
            }
            _ => {}
        }
        if matches!(n.kind, Kind::Struct | Kind::Enum | Kind::Union)
            && let Some(&b) = self.s.inside.get(&(a, x))
        {
            self.collect_tree(b, scope, parent);
        }
    }
    fn collect_use(&mut self, a: u32, x: u32, scope: u32, vis: u32, prefix: &mut Vec<u32>, global: bool) {
        let ast = self.ast(a);
        let n = ast.nodes[x as usize];
        let before = prefix.len();
        let mut global = global;
        if n.a != 0 {
            let p = ast.nodes[n.a as usize];
            global |= before == 0 && ast.tokens.kind[p.tok as usize] == b':';
            prefix.extend(ast.list(p.a).iter().map(|&s| ast.tokens.data[ast.nodes[s as usize].tok as usize]));
        }
        match ast.tokens.kind[n.tok as usize] {
            b'{' => {
                for &y in ast.list(n.b) {
                    self.collect_use(a, y, scope, vis, prefix, global);
                }
            }
            k => {
                let glob = k == b'*';
                let only_type = !glob && prefix.len() > 1 && prefix.last() == Some(&kw::self_);
                if only_type {
                    prefix.pop();
                }
                let mut name = ast.tokens.data[n.tok as usize];
                if name == kw::self_
                    && let Some(&last) = prefix.last()
                {
                    name = last;
                }
                let from = self.segments.len() as u32;
                self.segments.extend_from_slice(prefix);
                let path = (from, self.segments.len() as u32);
                let k = self.imports.len() as u32;
                self.imports.push(Import { scope, vis, path, global, ast: a, tok: n.tok, done: 0, busy: 0, found: [Res::NONE; 3] });
                if glob {
                    self.scopes[scope as usize].globs.push(k);
                } else if name != kw::underscore_ {
                    self.bind(scope, name, if only_type { TYPE } else { 7 }, vis, What::Import(k));
                } else {
                    self.scopes[scope as usize].hidden.push(k);
                }
            }
        }
        prefix.truncate(before);
    }

    // Looking up.

    fn sees(&self, from: u32, vis: u32) -> bool {
        let mut at = from;
        while vis != 0 && at != vis {
            if at == 0 {
                return false;
            }
            at = self.scopes[at as usize].parent;
        }
        true
    }
    /// A name in a module, enum or trait, as `from` sees it (0: whatever its visibility).
    pub fn member(&mut self, scope: u32, name: u32, space: u8, from: u32) -> Res {
        let mut k = self.names.get(&(scope, name)).copied().unwrap_or(0);
        let first = k;
        // Definitions hide imports that turn out to be for another namespace.
        while k != 0 {
            let b = self.bindings[k as usize];
            if let What::Def(d) = b.what
                && b.spaces & space != 0
                && (from == 0 || self.sees(from, b.vis))
            {
                return Res::new(To::Def(d), 0);
            }
            k = b.next;
        }
        k = first;
        while k != 0 {
            let b = self.bindings[k as usize];
            if let What::Import(i) = b.what
                && b.spaces & space != 0
                && (from == 0 || self.sees(from, b.vis))
            {
                let r = self.import(i, space);
                if r != Res::NONE {
                    return r;
                }
            }
            k = b.next;
        }
        if self.scopes[scope as usize].globs.is_empty() {
            return Res::NONE;
        }
        // What a glob gives can depend on who asks only if it is private to this module.
        let inside = from == 0 || self.sees(from, self.scopes[scope as usize].module);
        let key = (scope, name, space | (inside as u8) << 3);
        if let Some(&r) = self.cache.get(&key) {
            self.cycle |= r == Res::NONE && !self.unsure.is_empty();
            return r;
        }
        if self.asked.contains(&key) {
            self.cycle = true;
            return Res::NONE;
        }
        self.asked.push(key);
        let from_here = self.unsure.len();
        let outer = std::mem::replace(&mut self.cycle, false);
        let mut r = Res::NONE;
        for k in 0..self.scopes[scope as usize].globs.len() {
            let i = self.scopes[scope as usize].globs[k];
            if from != 0 && !self.sees(from, self.imports[i as usize].vis) {
                continue;
            }
            let To::Def(d) = self.import(i, TYPE).to() else { continue };
            let target = self.defs[d as usize].scope;
            if target == 0 {
                continue;
            }
            r = self.member(target, name, space, scope);
            if r != Res::NONE {
                break;
            }
        }
        self.asked.pop();
        self.settle(from_here, r);
        self.cache.insert(key, r);
        if r == Res::NONE && self.cycle {
            self.unsure.push(Unsure::Member(key));
        }
        self.leave(outer);
        r
    }
    /// Decides about the answers "there is none" that were given since `from` inside of a cycle.
    /// They hold as long as the question that they came back to has no other answer.
    fn settle(&mut self, from: usize, r: Res) {
        if r != Res::NONE {
            for u in self.unsure.drain(from..) {
                match u {
                    Unsure::Member(key) => _ = self.cache.remove(&key),
                    Unsure::Import(i, space) => self.imports[i as usize].done &= !space,
                }
            }
            self.cycle = false;
        } else if !self.cycle {
            self.unsure.truncate(from);
        }
    }
    /// At the outermost question everything is known.
    fn leave(&mut self, outer: bool) {
        self.cycle |= outer;
        if self.asked.is_empty() && self.open == 0 {
            self.unsure.clear();
            self.cycle = false;
        }
    }
    fn import(&mut self, i: u32, space: u8) -> Res {
        let m = &mut self.imports[i as usize];
        let slot = space.trailing_zeros() as usize;
        if m.done & space != 0 {
            let r = m.found[slot];
            self.cycle |= r == Res::NONE && !self.unsure.is_empty();
            return r;
        }
        if m.busy & space != 0 {
            self.cycle = true;
            return Res::NONE;
        }
        m.busy |= space;
        let (path, scope, global) = (m.path, m.scope, m.global);
        self.open += 1;
        let from_here = self.unsure.len();
        let outer = std::mem::replace(&mut self.cycle, false);
        let r = self.import_path(path, scope, global, space);
        self.open -= 1;
        self.settle(from_here, r);
        let m = &mut self.imports[i as usize];
        m.busy &= !space;
        m.done |= space;
        m.found[slot] = r;
        if r == Res::NONE && self.cycle {
            self.unsure.push(Unsure::Import(i, space));
        }
        self.leave(outer);
        r
    }
    fn import_path(&mut self, path: (u32, u32), scope: u32, global: bool, space: u8) -> Res {
        let krate = self.scopes[scope as usize].krate as usize;
        let mut at = Res::NONE;
        for k in path.0..path.1 {
            let name = self.segments[k as usize];
            let want = if k + 1 == path.1 { space } else { TYPE };
            at = if k == path.0 {
                match self.special(name, scope) {
                    Some(d) => Res::new(To::Def(d), 0),
                    None if global && self.s.crates[krate].unit.edition != 2015 => self.krate(krate, name),
                    None if self.s.crates[krate].unit.edition == 2015 => {
                        let root = self.defs[self.roots[krate] as usize].scope;
                        match self.member(root, name, want, scope) {
                            Res::NONE if want == TYPE => self.krate(krate, name),
                            r => r,
                        }
                    }
                    None => self.outside(name, want, scope),
                }
            } else {
                let To::Def(d) = at.to() else { return Res::NONE };
                match (name, self.defs[d as usize].scope) {
                    (_, 0) => return Res::NONE,
                    (kw::super_, s) => Res::new(To::Def(self.module_def[self.up(s) as usize]), 0),
                    (_, s) => self.member(s, name, want, scope),
                }
            };
            if at == Res::NONE {
                return at;
            }
        }
        if path.0 == path.1 && global && self.s.crates[krate].unit.edition != 2015 {
            return Res::NONE;
        }
        // `use *` and `use ::*` in edition 2015.
        if path.0 == path.1 { Res::new(To::Def(self.roots[krate]), 0) } else { at }
    }
    /// A crate that `std` uses, or one of those that it consists of.
    fn of_the_library(&self, name: u32) -> Option<u32> {
        let named = |n: &str| self.s.crates.iter().position(|c| c.unit.name == n);
        let std = named("std")?;
        named(self.s.names.get(name)).filter(|&k| k <= std).and_then(|k| self.roots.get(k)).copied()
    }
    fn krate(&self, krate: usize, name: u32) -> Res {
        let found = self.externs[krate].iter().find(|e| e.0 == name);
        found.map_or(Res::NONE, |e| Res::new(To::Def(e.1), 0))
    }
    /// `crate`, `self`, `super` and `$crate`.
    fn special(&self, name: u32, scope: u32) -> Option<u32> {
        let s = &self.scopes[scope as usize];
        match name {
            kw::crate_ => Some(self.roots[s.krate as usize]),
            kw::self_ => Some(self.module_def[s.module as usize]),
            kw::super_ => Some(self.module_def[self.up(s.module) as usize]),
            _ => self.dollar.get(&name).map(|&k| self.roots[k as usize]),
        }
    }
    /// A name in a scope or what is around it, up to the preludes.
    fn outside(&mut self, name: u32, space: u8, scope: u32) -> Res {
        let mut at = scope;
        loop {
            let r = self.member(at, name, space, scope);
            if r != Res::NONE {
                return r;
            }
            let s = &self.scopes[at as usize];
            if s.module == at {
                break;
            }
            at = s.parent;
        }
        let krate = self.scopes[scope as usize].krate as usize;
        if space == TYPE {
            let r = self.krate(krate, name);
            if r != Res::NONE {
                return r;
            }
        }
        if self.preludes[krate] != 0 {
            let r = self.member(self.preludes[krate], name, space, scope);
            if r != Res::NONE {
                return r;
            }
        }
        match self.primitives.get(&name) {
            Some(&p) if space == TYPE => Res::new(To::Primitive(p), 0),
            _ => Res::NONE,
        }
    }

    /// The traits that a module, enum or block has names for, not those around it, and the scope
    /// in which each is visible (0: everywhere). The last is its name, or 0 if it has another one here.
    fn traits_of(&mut self, scope: u32) -> Rc<Vec<Visible>> {
        if let Some(t) = self.traits.get(&scope) {
            return t.clone();
        }
        // Globs may lead back here, so this goes through all modules that can be reached.
        let mut out = vec![];
        // Each with the one whose glob leads there.
        let mut reached = vec![(scope, 0, usize::MAX)];
        let mut at = 0;
        while at < reached.len() {
            let (scope, through, from) = reached[at];
            let scope = scope as usize;
            at += 1;
            // `use cssparser::*;` does not bring its `ToCss` where there is a `use crate::ToCss;`.
            let hides = |s: &mut Self, mut by: usize, name: u32| {
                while name != 0 && by != usize::MAX {
                    let (scope, _, next) = reached[by];
                    if s.has_type(scope, name) {
                        return true;
                    }
                    by = next;
                }
                false
            };
            let mut add = |s: &mut Self, r: Res, vis: u32, binding: Option<u32>| {
                if let To::Def(d) = r.to()
                    && r.rest() == 0
                    && s.defs[d as usize].kind == Kind::Trait
                {
                    let vis = s.narrower(vis, through);
                    let name = s.defs[d as usize].name;
                    let name = if binding.is_some_and(|k| s.is_called(scope as u32, name, k)) { name } else { 0 };
                    if vis != NOWHERE && !hides(s, from, name) {
                        out.push((d, vis, name));
                    }
                }
            };
            for k in 0..self.scopes[scope].own.len() {
                let own = self.scopes[scope].own[k];
                let b = self.bindings[own as usize];
                let r = match b.what {
                    What::Def(d) => Res::new(To::Def(d), 0),
                    What::Import(i) => self.import(i, TYPE),
                };
                add(self, r, b.vis, Some(own));
            }
            for k in 0..self.scopes[scope].hidden.len() {
                let i = self.scopes[scope].hidden[k];
                let r = self.import(i, TYPE);
                add(self, r, self.imports[i as usize].vis, None);
            }
            let mut more: Vec<(u32, u32, usize)> = vec![];
            for k in 0..self.scopes[scope].globs.len() {
                let i = self.scopes[scope].globs[k];
                if let To::Def(d) = self.import(i, TYPE).to() {
                    let to = self.defs[d as usize].scope;
                    let vis = self.narrower(self.imports[i as usize].vis, through);
                    if to != 0 && vis != NOWHERE && !reached.iter().any(|r| r.0 == to && (r.1 == vis || r.1 == 0)) {
                        // What is known already includes all that can be reached from there.
                        match self.traits.get(&to).cloned() {
                            Some(t) => {
                                for &(d, v, name) in t.iter() {
                                    let v = self.narrower(v, vis);
                                    if v != NOWHERE && !hides(self, at - 1, name) {
                                        out.push((d, v, name));
                                    }
                                }
                            }
                            None => more.push((to, vis, at - 1)),
                        }
                    }
                }
            }
            reached.append(&mut more);
        }
        out.sort_unstable();
        out.dedup();
        let out = Rc::new(out);
        self.traits.insert(scope, out.clone());
        out
    }
    /// Whether a scope itself has a type, trait or module of this name.
    fn has_type(&mut self, scope: u32, name: u32) -> bool {
        let mut k = self.names.get(&(scope, name)).copied().unwrap_or(0);
        while k != 0 {
            let b = self.bindings[k as usize];
            let is = match b.what {
                What::Def(_) => b.spaces & TYPE != 0,
                What::Import(i) => self.import(i, TYPE) != Res::NONE,
            };
            if is {
                return true;
            }
            k = b.next;
        }
        false
    }
    /// Whether a binding of a scope has this name.
    fn is_called(&self, scope: u32, name: u32, binding: u32) -> bool {
        let mut k = self.names.get(&(scope, name)).copied().unwrap_or(0);
        while k != 0 && k != binding {
            k = self.bindings[k as usize].next;
        }
        k != 0
    }
    /// Where two things are both visible, each visible in a scope: `NOWHERE` if neither scope is
    /// inside the other.
    fn narrower(&self, a: u32, b: u32) -> u32 {
        match (a, b) {
            (NOWHERE, _) | (_, NOWHERE) => NOWHERE,
            (a, 0) => a,
            (0, b) => b,
            (a, b) if self.sees(a, b) => a,
            (a, b) if self.sees(b, a) => b,
            _ => NOWHERE,
        }
    }
    /// All traits whose methods can be called in a scope.
    pub fn traits_in(&mut self, scope: u32) -> Rc<Vec<u32>> {
        if let Some(t) = self.visible.get(&scope) {
            return t.clone();
        }
        let mut all = vec![];
        let mut at = scope;
        loop {
            all.extend_from_slice(&self.traits_of(at));
            if self.scopes[at as usize].module == at {
                break;
            }
            at = self.scopes[at as usize].parent;
        }
        let p = self.preludes[self.scopes[scope as usize].krate as usize];
        if p != 0 {
            all.extend_from_slice(&self.traits_of(p));
        }
        let mut all: Vec<u32> = all.into_iter().filter(|t| self.sees(scope, t.1)).map(|t| t.0).collect();
        all.sort_unstable();
        all.dedup();
        let all = Rc::new(all);
        self.visible.insert(scope, all.clone());
        all
    }

    /// Follows every import, to find those that lead nowhere.
    pub fn check_imports(&mut self) {
        for i in 0..self.imports.len() as u32 {
            let glob = self.ast(self.imports[i as usize].ast).tokens.kind[self.imports[i as usize].tok as usize] == b'*';
            let any = [TYPE, VALUE, MACRO].into_iter().any(|space| self.import(i, space) != Res::NONE);
            let m = &self.imports[i as usize];
            // Exported macros are not in scopes yet.
            let name = self.segments[m.path.0 as usize..m.path.1 as usize].last();
            if !any && (glob || !name.is_some_and(|n| self.s.crates.iter().any(|c| c.macros.contains_key(n)))) {
                self.error(m.ast, m.tok, "nothing to import with the name");
            }
        }
    }
    pub fn error(&mut self, a: u32, tok: u32, what: &str) {
        let (place, from) = self.s.place(a, tok);
        // A path may start with `::` or `<`.
        let kinds = &self.ast(a).tokens.kind;
        let tok = (tok as usize..kinds.len()).find(|&k| kinds[k] == ftl_syntax::lex::IDENT).map_or(tok, |k| k as u32);
        self.errors.push(format!("{place}: {what} `{}`{from}", self.s.names.get(self.ast(a).tokens.data[tok as usize])));
    }
}

impl Resolver<'_> {
    /// Gives back the memory of large tables, after the last question.
    pub fn give_back(&mut self) {
        (self.res, self.names, self.cache) = Default::default();
    }
    /// What takes how much memory, for `FTL_PROGRESS`.
    pub fn weights(&self) -> Vec<(&'static str, usize)> {
        use ftl_alloc::{of_map, of_vec};
        vec![
            ("definitions", of_vec(&self.defs)),
            ("scopes and imports", of_vec(&self.scopes) + of_vec(&self.bindings) + of_vec(&self.imports) + of_map(&self.names) + of_map(&self.cache)),
            ("meanings of names", of_vec(&self.res) + of_vec(&self.locals)),
        ]
    }
}
