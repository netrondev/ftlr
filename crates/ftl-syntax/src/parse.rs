//! Recursive descent, with precedence climbing for binary operators.

use crate::Error;
use crate::ast::{As, Ast, Event, Id, Kind as K, Node, What};
use crate::lex::{DOC, END_GROUP, EOF, GROUP, IDENT, LIFETIME, NUMBER, Names, TEXT, TYPE_GROUP, Tokens, kw};

type R<T> = Result<T, Error>;

/// Qualifiers of functions, closures, traits and impls.
pub mod qual {
    pub const CONST: u32 = 1;
    pub const ASYNC: u32 = 2;
    pub const UNSAFE: u32 = 4;
    pub const SAFE: u32 = 8;
    pub const EXTERN: u32 = 16;
    pub const DEFAULT: u32 = 32;
    pub const GEN: u32 = 64;
    pub const MOVE: u32 = 128;
    pub const STATIC: u32 = 256;
    pub const AUTO: u32 = 512;
    pub const NEGATIVE: u32 = 1024;
    pub const FINAL: u32 = 2048;
}

struct P<'a> {
    t: &'a Tokens,
    p: usize,
    nodes: Vec<Node>,
    extra: Vec<u32>,
    /// Elements of the lists being read.
    stack: Vec<u32>,
    /// In a condition, where `x {` does not start a struct.
    no_struct: bool,
    depth: u32,
    events: Vec<Event>,
    /// See `Event::end`.
    scope: u32,
    /// Of the item being read.
    item_attrs: u32,
    /// Where the path of a macro variable ends: what follows are not its arguments.
    path_end: usize,
}

/// Binding strength of the operators, weakest first.
const ASSIGN: u8 = 1;
const RANGE: u8 = 2;
const COMPARE: u8 = 5;
const UNARY: u8 = 13;

pub fn parse(src: &str, names: &mut Names) -> R<Ast> {
    parse_file(src, 0, As::Items, false, names)
}
/// `base` is where this file's text starts among the text of all files.
/// `old` is for the 2015 edition, where `async`, `await` and `try` are names.
pub fn parse_file(src: &str, base: u32, how: As, old: bool, names: &mut Names) -> R<Ast> {
    let mut t = crate::lex::lex(src, base, names)?;
    if old {
        let raw = [(kw::async_, "r#async"), (kw::await_, "r#await"), (kw::try_, "r#try")].map(|w| (w.0, names.intern(w.1.as_bytes())));
        for k in (0..t.len()).filter(|&k| t.kind[k] == IDENT) {
            if let Some(w) = raw.iter().find(|w| w.0 == t.data[k]) {
                t.data[k] = w.1;
            }
        }
    }
    parse_tokens(t, how).map_err(|e| Error { at: e.at - base, ..e })
}
/// Reads all of the tokens.
pub fn parse_tokens(t: Tokens, how: As) -> R<Ast> {
    let mut p = P::new(&t, 0, t.kind.len());
    let root = match how {
        As::Items => {
            let inner = p.attrs(true)?;
            let items = p.items(EOF)?;
            let file = p.node(K::File, 0, items, 0);
            p.with(inner, file)
        }
        As::Statements => p.block_rest(EOF, 0, 0)?,
        As::Exprs => {
            let list = p.commas(EOF, |s| {
                // `println!("{type}", type = 1)`
                if s.k(0) == IDENT && s.k(1) == b'=' && !s.two(1, b'=', b'=') {
                    let tok = s.tok();
                    s.p += 1;
                    let name = s.node(K::Path, tok, 0, 0);
                    let eq = s.tok();
                    s.p += 1;
                    let x = s.expr()?;
                    return Ok(s.node(K::Assign, eq, name, x));
                }
                s.expr()
            })?;
            p.p -= 1;
            p.node(K::ArrayExpr, 0, list, 0)
        }
        As::Expr | As::Type | As::Pattern => {
            match how {
                As::Expr => {
                    // A `;` after it is allowed and means nothing.
                    let x = p.expr()?;
                    p.eat(b';');
                    x
                }
                As::Type => p.ty()?,
                _ => p.pattern()?,
            }
        }
    };
    if p.k(0) != EOF {
        return p.err("unexpected tokens at the end");
    }
    let (nodes, extra, events) = (p.nodes, p.extra, p.events);
    Ok(Ast { root, tokens: t, nodes, extra, events })
}

/// The kinds of fragments that need the parser to find their end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fragment {
    Expr,
    Type,
    Path,
    Pattern,
    PatternNoOr,
    Statement,
    Block,
    Item,
    Meta,
    Vis,
}

/// Finds the ends of fragments in the arguments of a macro.
pub struct Fragments<'a>(P<'a>);

impl<'a> Fragments<'a> {
    pub fn new(t: &'a Tokens) -> Self {
        Fragments(P::new(t, 0, 0))
    }
    /// Where the fragment that starts at token `at` ends.
    pub fn end(&mut self, what: Fragment, at: usize) -> Option<usize> {
        let p = &mut self.0;
        p.p = at;
        p.no_struct = false;
        p.depth = 0;
        p.nodes.truncate(1);
        p.extra.truncate(1);
        p.stack.clear();
        p.events.clear();
        match what {
            Fragment::Expr if p.is_kw(0, kw::underscore_) || p.is_kw(0, kw::let_) => return None,
            Fragment::Expr => drop(p.expr().ok()?),
            Fragment::Type => drop(p.ty().ok()?),
            Fragment::Path => drop(p.path(false).ok()?),
            Fragment::Pattern => drop(p.pattern().ok()?),
            Fragment::PatternNoOr => drop(p.pattern_no_or().ok()?),
            Fragment::Block => drop(p.block(0).ok()?),
            Fragment::Vis => drop(p.vis()),
            Fragment::Item => {
                p.attrs(false).ok()?;
                p.item(true).ok()??;
            }
            // An empty one, as after a statement that `$($s:stmt)*` has taken without its `;`.
            Fragment::Statement if p.k(0) == b';' => p.p += 1,
            Fragment::Statement => {
                p.attrs(false).ok()?;
                if p.is_kw(0, kw::let_) {
                    p.let_statement(0).ok()?;
                } else if p.item(false).ok()?.is_none() {
                    p.expr().ok()?;
                }
            }
            Fragment::Meta => {
                if p.is_kw(0, kw::unsafe_) && p.k(1) == b'(' {
                    p.p = p.close(p.p + 1) + 1;
                    return Some(p.p);
                }
                p.path(true).ok()?;
                if matches!(p.k(0), b'(' | b'[' | b'{') {
                    p.p = p.close(p.p) + 1;
                } else if p.k(0) == b'=' && !p.two(0, b'=', b'>') {
                    p.p += 1;
                    p.expr().ok()?;
                }
            }
        }
        Some(p.p)
    }
}

impl<'a> P<'a> {
    fn new(t: &'a Tokens, p: usize, n: usize) -> Self {
        let mut nodes = Vec::with_capacity(n / 2 + 8);
        nodes.push(Node { kind: K::None, tok: 0, a: 0, b: 0 });
        // List 0 is empty, so that 0 can also mean "no list" where that makes no difference.
        let mut extra = Vec::with_capacity(n / 3 + 8);
        extra.push(0);
        P { t, p, nodes, extra, stack: vec![], no_struct: false, depth: 0, events: vec![], scope: u32::MAX, item_attrs: 0, path_end: usize::MAX }
    }
    fn event(&mut self, what: What, node: Id) {
        self.events.push(Event { what, node, end: self.scope, attrs: self.item_attrs });
    }
    fn call(&mut self, how: As, tok: u32, path: Id, open: usize) -> Id {
        let x = self.node(K::MacroCall, tok, path, open as u32);
        self.event(What::Call(how), x);
        x
    }
    fn k(&self, n: usize) -> u8 {
        self.t.kind[self.p + n]
    }
    fn err<T>(&self, what: &'static str) -> R<T> {
        Err(Error { at: self.t.start[self.p], what })
    }
    fn tok(&self) -> u32 {
        self.p as u32
    }
    /// Whether token `n` and the next are characters that touch.
    fn joint(&self, n: usize) -> bool {
        self.t.start[self.p + n].wrapping_add(1) == self.t.start[self.p + n + 1]
    }
    fn two(&self, n: usize, a: u8, b: u8) -> bool {
        self.k(n) == a && self.t.kind[(self.p + n + 1).min(self.t.kind.len() - 1)] == b && self.joint(n)
    }
    fn eat(&mut self, k: u8) -> bool {
        let y = self.k(0) == k;
        self.p += y as usize;
        y
    }
    fn eat2(&mut self, a: u8, b: u8) -> bool {
        let y = self.two(0, a, b);
        self.p += 2 * y as usize;
        y
    }
    fn want(&mut self, k: u8, what: &'static str) -> R<()> {
        if self.eat(k) { Ok(()) } else { self.err(what) }
    }
    fn is_kw(&self, n: usize, w: u32) -> bool {
        self.k(n) == IDENT && self.t.data[self.p + n] == w
    }
    fn eat_kw(&mut self, w: u32) -> bool {
        let y = self.is_kw(0, w);
        self.p += y as usize;
        y
    }
    fn want_kw(&mut self, w: u32, what: &'static str) -> R<()> {
        if self.eat_kw(w) { Ok(()) } else { self.err(what) }
    }
    /// An identifier that is not a reserved word.
    fn is_name(&self, n: usize) -> bool {
        self.k(n) == IDENT && self.t.data[self.p + n] > kw::while_ && self.t.data[self.p + n] != kw::underscore_
    }
    fn name(&mut self) -> R<u32> {
        if !self.is_name(0) {
            return self.err("expected a name");
        }
        self.p += 1;
        Ok(self.p as u32 - 1)
    }
    fn is_path_start(&self) -> bool {
        self.is_name(0)
            || self.two(0, b':', b':')
            || matches!(self.k(0), b'<' | TYPE_GROUP)
            || (self.k(0) == IDENT && matches!(self.t.data[self.p], kw::self_ | kw::Self_ | kw::super_ | kw::crate_))
            || self.k(0) == b'$'
            // A type that a procedural macro put in a group.
            || self.k(0) == GROUP && self.two(self.close(self.p) + 1 - self.p, b':', b':')
    }
    fn close(&self, open: usize) -> usize {
        self.t.data[open] as usize
    }

    fn node(&mut self, kind: K, tok: u32, a: u32, b: u32) -> Id {
        self.nodes.push(Node { kind, tok, a, b });
        self.nodes.len() as u32 - 1
    }
    fn pack(&mut self, xs: &[u32]) -> u32 {
        self.extra.push(xs.len() as u32);
        self.extra.extend_from_slice(xs);
        (self.extra.len() - xs.len() - 1) as u32
    }
    fn finish(&mut self, from: usize) -> u32 {
        if self.stack.len() == from {
            return 0;
        }
        self.extra.push((self.stack.len() - from) as u32);
        let at = self.extra.len() as u32 - 1;
        self.extra.extend(self.stack.drain(from..));
        at
    }
    /// Elements separated by commas up to the closing token, which is read too.
    fn commas(&mut self, end: u8, mut f: impl FnMut(&mut Self) -> R<Id>) -> R<u32> {
        let from = self.stack.len();
        let outer = std::mem::replace(&mut self.no_struct, false);
        while !self.eat(end) {
            let x = f(self)?;
            self.stack.push(x);
            if !self.eat(b',') {
                self.want(end, "expected `,` or the end of the list")?;
                break;
            }
        }
        self.no_struct = outer;
        Ok(self.finish(from))
    }

    fn attrs(&mut self, inner: bool) -> R<u32> {
        let from = self.stack.len();
        loop {
            if self.k(0) == DOC {
                if (self.t.data[self.p] == 1) != inner {
                    break;
                }
                let x = self.node(K::Attr, self.tok(), 0, 0);
                self.stack.push(x);
                self.p += 1;
                continue;
            }
            let n = 1 + inner as usize;
            if self.k(0) != b'#' || (inner && self.k(1) != b'!') || self.k(n) != b'[' {
                break;
            }
            let open = self.p + n;
            let x = self.node(K::Attr, open as u32, 0, 0);
            self.stack.push(x);
            self.p = self.close(open) + 1;
        }
        Ok(self.finish(from))
    }
    fn with(&mut self, attrs: u32, x: Id) -> Id {
        let end = self.tok();
        if attrs == 0 { x } else { self.node(K::With, end, attrs, x) }
    }

    // Items.

    fn items(&mut self, end: u8) -> R<u32> {
        let from = self.stack.len();
        while self.k(0) != end {
            let attrs = self.attrs(false)?;
            self.item_attrs = attrs;
            let Some(x) = self.item(true)? else { return self.err("expected an item") };
            let x = self.with(attrs, x);
            self.stack.push(x);
            while self.eat(b';') {}
        }
        Ok(self.finish(from))
    }
    fn body_items(&mut self) -> R<(u32, u32)> {
        self.want(b'{', "expected `{`")?;
        let attrs = self.attrs(true)?;
        let items = self.items(b'}')?;
        self.p += 1;
        // A body without items still differs from no body.
        Ok((if items == 0 { self.pack(&[]) } else { items }, attrs))
    }
    fn vis(&mut self) -> Id {
        let tok = self.tok();
        // `crate::x` is a path.
        if !self.eat_kw(kw::pub_) {
            return 0;
        }
        let mut at = 0;
        if self.k(0) == b'(' && self.k(1) == IDENT {
            let w = self.t.data[self.p + 1];
            let alone = matches!(w, kw::crate_ | kw::self_ | kw::super_) && self.k(2) == b')';
            if alone || w == kw::in_ {
                at = self.tok();
                self.p = self.close(self.p) + 1;
            }
        }
        // Who may implement the trait: `pub impl(crate) trait`.
        if self.is_kw(0, kw::impl_) && self.k(1) == b'(' {
            self.p = self.close(self.p + 1) + 1;
        }
        self.node(K::Vis, tok, at, 0)
    }

    /// An item, or `None` if the tokens start something else. `outside` is false among statements,
    /// where a macro call is an expression.
    fn item(&mut self, outside: bool) -> R<Option<Id>> {
        let start = self.p;
        if self.k(0) == IDENT && !outside && self.is_name(0) && !(kw::async_..=kw::macro_rules_).contains(&self.t.data[self.p]) {
            return Ok(None);
        }
        let vis = self.vis();
        let mut q = 0;
        if self.is_kw(0, kw::default_) && self.k(1) == IDENT && self.t.data[self.p + 1] != kw::as_ {
            self.p += 1;
            q |= qual::DEFAULT;
        }
        if self.is_kw(0, kw::final_) && [kw::fn_, kw::const_, kw::async_, kw::unsafe_, kw::type_, kw::extern_].iter().any(|&w| self.is_kw(1, w)) {
            self.p += 1;
            q |= qual::FINAL;
        }
        // Qualifiers, up to the word that says what this is.
        loop {
            if self.k(0) != IDENT {
                break;
            }
            let next = |w: &[u32]| self.k(1) == IDENT && w.contains(&self.t.data[self.p + 1]);
            let bit = match self.t.data[self.p] {
                kw::const_ if next(&[kw::fn_, kw::unsafe_, kw::async_, kw::extern_, kw::safe_, kw::trait_, kw::impl_, kw::auto_, kw::gen_]) => qual::CONST,
                kw::async_ if next(&[kw::fn_, kw::unsafe_, kw::extern_, kw::gen_, kw::safe_]) => qual::ASYNC,
                kw::gen_ if next(&[kw::fn_, kw::unsafe_, kw::extern_]) => qual::GEN,
                kw::unsafe_ if self.k(1) == IDENT => qual::UNSAFE,
                kw::safe_ if next(&[kw::fn_, kw::extern_, kw::static_]) => qual::SAFE,
                kw::auto_ if next(&[kw::trait_]) => qual::AUTO,
                kw::extern_ if next(&[kw::fn_]) || (self.k(1) == TEXT && self.is_kw(2, kw::fn_)) => {
                    self.p += (self.k(1) == TEXT) as usize;
                    qual::EXTERN
                }
                _ => break,
            };
            self.p += 1;
            q |= bit;
        }
        let word = if self.k(0) == IDENT { self.t.data[self.p] } else { u32::MAX };
        let tok = self.tok();
        let x = match word {
            kw::fn_ => {
                self.p += 1;
                self.function(vis, q)?
            }
            kw::struct_ => {
                self.p += 1;
                self.structure(K::Struct, vis)?
            }
            kw::union_ if self.is_name(1) => {
                self.p += 1;
                self.structure(K::Union, vis)?
            }
            kw::enum_ => {
                self.p += 1;
                let name = self.name()?;
                let g = self.generics()?;
                let g = self.wheres(g)?;
                self.want(b'{', "expected `{`")?;
                let variants = self.commas(b'}', Self::variant)?;
                let a = self.pack(&[vis, g, variants]);
                self.node(K::Enum, name, a, 0)
            }
            kw::trait_ => {
                self.p += 1;
                let name = self.name()?;
                let g = self.generics()?;
                let mut bounds = if self.eat(b':') { self.bounds()? } else { 0 };
                let alias = self.eat(b'=');
                if alias {
                    bounds = self.bounds()?;
                }
                let g = self.wheres(g)?;
                let (items, attrs) = if alias { (0, 0) } else { self.body_items()? };
                if alias {
                    self.want(b';', "expected `;`")?;
                }
                let a = self.pack(&[vis, g, bounds, items, q]);
                let x = self.node(K::Trait, name, a, 0);
                self.with(attrs, x)
            }
            kw::impl_ => self.implementation(vis, q)?,
            kw::type_ => {
                self.p += 1;
                self.alias(vis)?
            }
            kw::const_ if self.k(1) != b'{' && !self.is_kw(1, kw::move_) && self.k(1) != b'|' && !self.is_kw(1, kw::async_) => {
                self.p += 1;
                let name = if self.eat_kw(kw::underscore_) || self.eat_kw(kw::mut_) { self.tok() - 1 } else { self.name()? };
                let g = self.generics()?;
                let ty = if self.eat(b':') { self.ty()? } else { 0 };
                let mut g = self.wheres(g)?;
                let v = if self.eat(b'=') { self.expr()? } else { 0 };
                g = self.wheres(g)?;
                self.want(b';', "expected `;`")?;
                let a = self.pack(&[vis, g, ty, v]);
                self.node(K::Const, name, a, 0)
            }
            kw::static_ if self.k(1) == IDENT && !self.is_kw(1, kw::move_) && !self.is_kw(1, kw::async_) => {
                self.p += 1;
                let m = self.eat_kw(kw::mut_);
                let name = self.name()?;
                let ty = if self.eat(b':') { self.ty()? } else { 0 };
                let v = if self.eat(b'=') { self.expr()? } else { 0 };
                self.want(b';', "expected `;`")?;
                let a = self.pack(&[vis, ty, v, m as u32]);
                self.node(K::Static, name, a, 0)
            }
            kw::mod_ => {
                self.p += 1;
                let name = self.name()?;
                let outer = (self.scope, self.item_attrs);
                let file = self.eat(b';');
                let (items, attrs) = if file {
                    (0, 0)
                } else {
                    let list = self.item_attrs as usize;
                    let shared =
                        (1..=self.extra[list] as usize).any(|k| self.t.data[self.nodes[self.extra[list + k] as usize].tok as usize + 1] == kw::macro_use_);
                    if !shared && self.k(0) == b'{' {
                        self.scope = self.close(self.p) as u32;
                    }
                    self.event(What::Open, name);
                    self.body_items()?
                };
                (self.scope, self.item_attrs) = outer;
                let a = self.pack(&[vis, items]);
                let x = self.node(K::Mod, name, a, 0);
                self.event(if file { What::File } else { What::Close }, x);
                self.with(attrs, x)
            }
            kw::use_ => {
                self.p += 1;
                let tree = self.use_tree()?;
                self.want(b';', "expected `;`")?;
                let a = self.pack(&[vis, tree]);
                self.node(K::Use, tok, a, 0)
            }
            kw::extern_ if self.is_kw(1, kw::crate_) => {
                self.p += 2;
                let name = self.tok();
                if !self.eat_kw(kw::self_) {
                    self.name()?;
                }
                let alias = if self.eat_kw(kw::as_) {
                    self.p += 1;
                    self.tok() - 1
                } else {
                    0
                };
                self.want(b';', "expected `;`")?;
                let a = self.pack(&[vis, alias]);
                self.node(K::ExternCrate, name, a, 0)
            }
            kw::extern_ if self.k(1) == b'{' || (self.k(1) == TEXT && self.k(2) == b'{') => {
                self.p += 1;
                let abi = if self.eat(TEXT) { self.tok() - 1 } else { 0 };
                let (items, attrs) = self.body_items()?;
                let x = self.node(K::ExternBlock, tok, items, abi);
                self.with(attrs, x)
            }
            kw::macro_rules_ if self.k(1) == b'!' && self.k(2) == IDENT => {
                let open = self.p + 3;
                let x = self.node(K::MacroDef, tok + 2, vis, open as u32);
                self.event(What::Def, x);
                self.after_macro(open)?;
                x
            }
            kw::macro_ if self.is_name(1) => {
                let name = tok + 1;
                let open = self.p + 2;
                self.p = self.close(open) + 1;
                if self.t.kind[open] == b'(' {
                    self.p = self.close(self.p) + 1;
                }
                let x = self.node(K::MacroDef, name, vis, open as u32);
                self.event(What::Def, x);
                x
            }
            _ if outside && q == 0 && self.is_path_start() => {
                let path = self.path(false)?;
                if self.k(0) != b'!' {
                    return self.err("expected an item");
                }
                let open = self.p + 1;
                self.after_macro(open)?;
                self.call(As::Items, tok, path, open)
            }
            _ if vis != 0 || q & !(qual::UNSAFE | qual::DEFAULT) != 0 => return self.err("expected an item"),
            _ => {
                self.p = start;
                return Ok(None);
            }
        };
        Ok(Some(x))
    }
    /// Skips a macro's bracket, and the `;` that has to follow round and square ones.
    fn after_macro(&mut self, open: usize) -> R<()> {
        let k = self.t.kind[open];
        self.p = open;
        if !matches!(k, b'(' | b'[' | b'{') {
            return self.err("expected a bracket");
        }
        self.p = self.close(open) + 1;
        if k == b'{' || self.k(0) == EOF { Ok(()) } else { self.want(b';', "expected `;`") }
    }

    fn function(&mut self, vis: Id, q: u32) -> R<Id> {
        let name = self.name()?;
        let g = self.generics()?;
        self.want(b'(', "expected `(`")?;
        let params = self.commas(b')', Self::param)?;
        let ret = if self.eat2(b'-', b'>') { self.ty()? } else { 0 };
        let g = self.wheres(g)?;
        let body = if self.eat(b';') { 0 } else { self.block(0)? };
        let a = self.pack(&[vis, g, params, ret, body, q]);
        Ok(self.node(K::Fn, name, a, 0))
    }
    fn dots(&mut self) -> Option<Id> {
        let tok = self.tok();
        let y = self.two(0, b'.', b'.') && self.two(1, b'.', b'.');
        self.p += 3 * y as usize;
        y.then(|| self.node(K::Variadic, tok, 0, 0))
    }
    fn param(&mut self) -> R<Id> {
        let attrs = self.attrs(false)?;
        let x = self.bare_param()?;
        Ok(self.with(attrs, x))
    }
    fn bare_param(&mut self) -> R<Id> {
        if let Some(x) = self.dots() {
            return Ok(x);
        }
        // `self` with what may come before it.
        let mut n = 0;
        let mut form = 0;
        if self.k(0) == b'&' {
            n += 1;
            form |= 1;
            if self.k(n) == LIFETIME {
                n += 1;
                form |= 4;
            }
        }
        if self.is_kw(n, kw::mut_) {
            n += 1;
            form |= 2;
        }
        if self.is_kw(n, kw::self_) && !self.two(n + 1, b':', b':') {
            self.p += n + 1;
            let tok = self.tok() - 1;
            let ty = if self.eat(b':') { self.ty()? } else { 0 };
            return Ok(self.node(K::SelfParam, tok, form, ty));
        }
        let (p, nodes, extra, events) = (self.p, self.nodes.len(), self.extra.len(), self.events.len());
        let from = self.stack.len();
        if let Ok(pat) = self.pattern_no_or()
            && self.k(0) == b':'
            && !self.two(0, b':', b':')
        {
            self.p += 1;
            let ty = match self.dots() {
                Some(x) => x,
                None => self.ty()?,
            };
            return Ok(self.node(K::Param, p as u32, pat, ty));
        }
        // Traits of the 2015 edition may leave out the name.
        self.p = p;
        self.nodes.truncate(nodes);
        self.extra.truncate(extra);
        self.events.truncate(events);
        self.stack.truncate(from);
        let ty = self.ty()?;
        Ok(self.node(K::Param, p as u32, 0, ty))
    }

    fn structure(&mut self, kind: K, vis: Id) -> R<Id> {
        let name = self.name()?;
        let g = self.generics()?;
        let mut g = self.wheres(g)?;
        let body = self.variant_body()?;
        if body == 0 || self.nodes[body as usize].kind == K::Tuple {
            g = self.wheres(g)?;
            self.want(b';', "expected `;`")?;
        }
        let a = self.pack(&[vis, g, body]);
        Ok(self.node(kind, name, a, 0))
    }
    fn variant_body(&mut self) -> R<Id> {
        let tok = self.tok();
        if self.eat(b'{') {
            let x = self.commas(b'}', |s| {
                let attrs = s.attrs(false)?;
                let vis = s.vis();
                let name = s.name()?;
                s.want(b':', "expected `:`")?;
                let ty = s.ty()?;
                if s.eat(b'=') {
                    s.expr()?;
                }
                let x = s.node(K::Field, name, vis, ty);
                Ok(s.with(attrs, x))
            })?;
            Ok(self.node(K::Fields, tok, x, 0))
        } else if self.eat(b'(') {
            let x = self.commas(b')', |s| {
                let attrs = s.attrs(false)?;
                let vis = s.vis();
                let tok = s.tok();
                let ty = s.ty()?;
                let x = s.node(K::Field, tok, vis, ty);
                Ok(s.with(attrs, x))
            })?;
            Ok(self.node(K::Tuple, tok, x, 0))
        } else {
            Ok(0)
        }
    }
    fn variant(&mut self) -> R<Id> {
        let attrs = self.attrs(false)?;
        self.vis();
        let name = self.name()?;
        let body = self.variant_body()?;
        let value = if self.eat(b'=') { self.expr()? } else { 0 };
        let x = self.node(K::Variant, name, body, value);
        Ok(self.with(attrs, x))
    }
    fn implementation(&mut self, vis: Id, mut q: u32) -> R<Id> {
        let tok = self.tok();
        self.p += 1;
        // `impl <T as X>::Y {` has no generics but starts the same way.
        let is_type = self.k(0) == b'<'
            && !matches!(self.k(1), b'>' | b'#' | LIFETIME)
            && !self.is_kw(1, kw::const_)
            && !(self.is_name(1) && (matches!(self.k(2), b'>' | b',' | b'=') || (self.k(2) == b':' && !self.two(2, b':', b':'))));
        let g = if is_type { 0 } else { self.generics()? };
        if self.eat_kw(kw::const_) {
            q |= qual::CONST;
        }
        if self.k(0) == b'!' && self.k(1) != b'{' {
            self.p += 1;
            q |= qual::NEGATIVE;
        }
        let mut ty = self.ty()?;
        let mut of = 0;
        if self.eat_kw(kw::for_) {
            of = ty;
            ty = self.ty()?;
        }
        let g = self.wheres(g)?;
        let (items, attrs) = self.body_items()?;
        let a = self.pack(&[g, of, ty, items, q, vis]);
        let x = self.node(K::Impl, tok, a, 0);
        Ok(self.with(attrs, x))
    }
    fn alias(&mut self, vis: Id) -> R<Id> {
        let name = self.name()?;
        let g = self.generics()?;
        let bounds = if self.eat(b':') { self.bounds()? } else { 0 };
        let g = self.wheres(g)?;
        let ty = if self.eat(b'=') { self.ty()? } else { 0 };
        let g = self.wheres(g)?;
        self.want(b';', "expected `;`")?;
        let a = self.pack(&[vis, g, bounds, ty]);
        Ok(self.node(K::TypeAlias, name, a, 0))
    }
    fn use_tree(&mut self) -> R<Id> {
        let start = self.tok();
        let from = self.stack.len();
        let root = self.eat2(b':', b':');
        loop {
            let tok = self.tok();
            let list = self.k(0) == b'{';
            if list || self.k(0) == b'*' {
                self.p += 1;
                let segments = self.finish(from);
                let path = if segments != 0 || root { self.node(K::Path, start, segments, 0) } else { 0 };
                let inner = if list { self.commas(b'}', Self::use_tree)? } else { 0 };
                return Ok(self.node(K::UseTree, tok, path, inner));
            }
            if self.k(0) == b'$' {
                self.p += 1;
            }
            if self.k(0) != IDENT {
                return self.err("expected a name");
            }
            self.p += 1;
            let x = self.node(K::Segment, self.tok() - 1, 0, 0);
            self.stack.push(x);
            if !self.eat2(b':', b':') {
                break;
            }
        }
        let segments = self.finish(from);
        let path = self.node(K::Path, start, segments, 0);
        let alias = if self.eat_kw(kw::as_) {
            self.p += 1;
            self.tok() - 1
        } else {
            self.tok() - 1
        };
        Ok(self.node(K::UseTree, alias, path, 0))
    }

    // Generics.

    fn generics(&mut self) -> R<Id> {
        let tok = self.tok();
        if !self.eat(b'<') {
            return Ok(0);
        }
        let list = self.generic_params()?;
        Ok(self.node(K::Generics, tok, list, 0))
    }
    fn generic_params(&mut self) -> R<u32> {
        self.commas(b'>', |s| {
            let attrs = s.attrs(false)?;
            let tok = s.tok();
            let x = if s.eat(LIFETIME) {
                let bounds = if s.eat(b':') { s.bounds()? } else { 0 };
                s.node(K::LifetimeParam, tok, bounds, 0)
            } else if s.eat_kw(kw::const_) {
                let name = s.name()?;
                s.want(b':', "expected `:`")?;
                let ty = s.ty()?;
                let default = if s.eat(b'=') { s.const_arg()? } else { 0 };
                s.node(K::ConstParam, name, ty, default)
            } else {
                let name = s.name()?;
                let bounds = if s.eat(b':') { s.bounds()? } else { 0 };
                let default = if s.eat(b'=') { s.ty()? } else { 0 };
                s.node(K::TypeParam, name, bounds, default)
            };
            Ok(s.with(attrs, x))
        })
    }
    /// Adds a `where` clause to generics.
    fn wheres(&mut self, g: Id) -> R<Id> {
        let tok = self.tok();
        if !self.eat_kw(kw::where_) {
            return Ok(g);
        }
        let from = self.stack.len();
        let (params, old) = if g == 0 { (0, 0) } else { (self.nodes[g as usize].a, self.nodes[g as usize].b) };
        for k in 0..self.extra[old as usize] {
            let x = self.extra[(old + 1 + k) as usize];
            self.stack.push(x);
        }
        while !(matches!(self.k(0), b'{' | b';' | b'=' | EOF)) {
            let attrs = self.attrs(false)?;
            let at = self.tok();
            let x = if self.eat(LIFETIME) { self.node(K::Lifetime, at, 0, 0) } else { self.ty()? };
            self.want(b':', "expected `:`")?;
            let bounds = self.bounds()?;
            let x = self.node(K::Where, at, x, bounds);
            let x = self.with(attrs, x);
            self.stack.push(x);
            if !self.eat(b',') {
                break;
            }
        }
        let list = self.finish(from);
        Ok(self.node(K::Generics, tok, params, list))
    }
    fn for_all(&mut self) -> R<Option<(u32, u32)>> {
        if !(self.is_kw(0, kw::for_) && self.k(1) == b'<') {
            return Ok(None);
        }
        let tok = self.tok();
        self.p += 2;
        Ok(Some((tok, self.generic_params()?)))
    }
    fn bounds(&mut self) -> R<u32> {
        let from = self.stack.len();
        loop {
            let round = self.k(0) == b'(';
            let starts = matches!(self.k(0), LIFETIME | b'?' | b'~' | b'!')
                || (self.k(0) == b'[' && self.is_kw(1, kw::const_))
                || self.is_kw(0, kw::for_)
                || self.is_kw(0, kw::const_)
                || self.is_kw(0, kw::use_)
                || self.is_path_start();
            if !starts && !round {
                break;
            }
            self.p += round as usize;
            let x = self.bound()?;
            self.stack.push(x);
            if round {
                self.want(b')', "expected `)`")?;
            }
            if self.k(0) != b'+' || self.two(0, b'+', b'=') {
                break;
            }
            self.p += 1;
        }
        Ok(self.finish(from))
    }
    fn bound(&mut self) -> R<Id> {
        let tok = self.tok();
        if self.eat(LIFETIME) {
            return Ok(self.node(K::Lifetime, tok, 0, 0));
        }
        if self.eat_kw(kw::use_) {
            self.want(b'<', "expected `<`")?;
            let list = self.commas(b'>', |s| {
                s.p += 1;
                Ok(s.node(K::Lifetime, s.tok() - 1, 0, 0))
            })?;
            return Ok(self.node(K::Capture, tok, list, 0));
        }
        let mut all = self.for_all()?;
        loop {
            match self.k(0) {
                b'?' | b'~' | b'!' => self.p += 1,
                b'[' => self.p = self.close(self.p) + 1,
                _ if self.eat_kw(kw::const_) => {}
                _ if self.is_kw(0, kw::async_) && !self.two(1, b':', b':') => self.p += 1,
                _ => break,
            }
        }
        if all.is_none() {
            all = self.for_all()?;
        }
        let path = self.path(false)?;
        let x = self.node(K::Bound, tok, path, 0);
        Ok(match all {
            Some((tok, list)) => self.node(K::ForAll, tok, list, x),
            None => x,
        })
    }

    // Paths.

    /// In expressions arguments need `::<`, because `<` compares there.
    fn path(&mut self, expr: bool) -> R<Id> {
        // Not in what `$p:path` stands for.
        if expr && let Some(end) = self.t.whole_at(self.p) {
            let (p, nodes, extra, stack) = (self.p, self.nodes.len(), self.extra.len(), self.stack.len());
            let outer = std::mem::replace(&mut self.path_end, end);
            let path = self.path_of(false);
            self.path_end = outer;
            if let Ok(x) = path
                && self.p == end
            {
                return Ok(x);
            }
            self.p = p;
            self.nodes.truncate(nodes);
            self.extra.truncate(extra);
            self.stack.truncate(stack);
        }
        self.path_of(expr)
    }
    fn path_of(&mut self, expr: bool) -> R<Id> {
        let start = self.tok();
        let from = self.stack.len();
        let mut of = 0;
        if self.eat(TYPE_GROUP) || self.eat(GROUP) {
            let ty = self.ty()?;
            self.want(END_GROUP, "expected the end of the type")?;
            if !self.eat2(b':', b':') {
                let path = self.nodes[ty as usize].kind == K::Path;
                return if path { Ok(ty) } else { self.err("expected `::`") };
            }
            of = self.node(K::QSelf, start, ty, 0);
        } else if self.eat(b'<') {
            let ty = self.ty()?;
            let tr = if self.eat_kw(kw::as_) { self.path(false)? } else { 0 };
            self.want(b'>', "expected `>`")?;
            of = self.node(K::QSelf, start, ty, tr);
            if !self.eat2(b':', b':') {
                return self.err("expected `::`");
            }
        } else {
            self.eat2(b':', b':');
        }
        loop {
            self.eat(b'$');
            let special = self.k(0) == IDENT && matches!(self.t.data[self.p], kw::self_ | kw::Self_ | kw::super_ | kw::crate_);
            if !special && !self.is_name(0) {
                return self.err("expected a path");
            }
            self.p += 1;
            let x = self.segment(expr)?;
            self.stack.push(x);
            if !self.two(0, b':', b':') || matches!(self.t.kind[self.p + 2], b'{' | b'*') {
                break;
            }
            self.p += 2;
        }
        let list = self.finish(from);
        Ok(self.node(K::Path, start, list, of))
    }
    /// The arguments after a segment's name.
    fn segment(&mut self, expr: bool) -> R<Id> {
        let tok = self.tok() - 1;
        if self.p == self.path_end {
            return Ok(self.node(K::Segment, tok, 0, 0));
        }
        let turbofish = self.two(0, b':', b':') && matches!(self.t.kind[self.p + 2], b'<' | b'(');
        if (turbofish && self.t.kind[self.p + 2] == b'<') || (!expr && self.k(0) == b'<' && !self.two(0, b'<', b'=')) {
            self.p += 1 + 2 * turbofish as usize;
            let list = self.commas(b'>', Self::generic_arg)?;
            let list = if list == 0 { self.pack(&[]) } else { list };
            return Ok(self.node(K::Segment, tok, list, 0));
        }
        if !expr && (self.k(0) == b'(' || turbofish) {
            self.p += 1 + 2 * turbofish as usize;
            let list = if self.two(0, b'.', b'.') {
                // `method(..)` in bounds.
                self.p += 2;
                self.want(b')', "expected `)`")?;
                0
            } else {
                self.commas(b')', Self::ty)?
            };
            let ret = if self.eat2(b'-', b'>') { self.ty_no_plus()? } else { 0 };
            let list = if list == 0 { self.pack(&[]) } else { list };
            return Ok(self.node(K::Segment, tok, list, ret));
        }
        Ok(self.node(K::Segment, tok, 0, 0))
    }
    fn const_arg(&mut self) -> R<Id> {
        match self.k(0) {
            b'{' => self.block(0),
            NUMBER | TEXT | b'-' | GROUP => self.unary(),
            _ if self.is_kw(0, kw::true_) || self.is_kw(0, kw::false_) => self.unary(),
            _ if self.is_kw(0, kw::const_) && self.k(1) == b'{' => self.unary(),
            _ => self.ty(),
        }
    }
    fn generic_arg(&mut self) -> R<Id> {
        let tok = self.tok();
        if self.eat(LIFETIME) {
            return Ok(self.node(K::Lifetime, tok, 0, 0));
        }
        let x = self.const_arg()?;
        if self.eat(b'=') {
            let v = self.const_arg()?;
            let a = self.pack(&[x, v]);
            return Ok(self.node(K::Assoc, tok, a, 0));
        }
        if self.k(0) == b':' {
            self.p += 1;
            let bounds = self.bounds()?;
            let a = self.pack(&[x, 0]);
            return Ok(self.node(K::Assoc, tok, a, bounds));
        }
        Ok(x)
    }

    // Types.

    fn ty(&mut self) -> R<Id> {
        self.ty_with(true)
    }
    fn ty_no_plus(&mut self) -> R<Id> {
        self.ty_with(false)
    }
    fn nest(&mut self) -> R<()> {
        self.depth += 1;
        if self.depth > 2000 { self.err("nested too deeply") } else { Ok(()) }
    }
    fn ty_with(&mut self, plus: bool) -> R<Id> {
        self.nest()?;
        let x = self.ty_inner(plus)?;
        self.depth -= 1;
        Ok(x)
    }
    fn ty_inner(&mut self, plus: bool) -> R<Id> {
        let tok = self.tok();
        match self.k(0) {
            b'!' => {
                self.p += 1;
                Ok(self.node(K::Never, tok, 0, 0))
            }
            b'(' => {
                self.p += 1;
                // `(T)` is `T`, `(T,)` is a tuple.
                let end = self.close(self.p - 1);
                let comma = self.t.kind[end - 1] == b',';
                let list = self.commas(b')', Self::ty)?;
                if self.extra[list as usize] == 1 && !comma {
                    let x = self.extra[list as usize + 1];
                    return if plus { self.more_bounds(tok, x) } else { Ok(x) };
                }
                Ok(self.node(K::TupleType, tok, list, 0))
            }
            b'[' => {
                self.p += 1;
                let x = self.ty()?;
                let y = if self.eat(b';') { self.inside(Self::expr)? } else { 0 };
                self.want(b']', "expected `]`")?;
                Ok(self.node(if y == 0 { K::Slice } else { K::Array }, tok, x, y))
            }
            b'&' => {
                self.p += 1;
                let life = if self.eat(LIFETIME) { self.tok() - 1 } else { 0 };
                let m = self.eat_kw(kw::mut_);
                let x = self.ty_no_plus()?;
                Ok(self.node(if m { K::RefMut } else { K::Ref }, tok, x, life))
            }
            b'*' => {
                self.p += 1;
                let m = self.eat_kw(kw::mut_);
                if !m {
                    self.want_kw(kw::const_, "expected `const` or `mut`")?;
                }
                let x = self.ty_no_plus()?;
                Ok(self.node(if m { K::PtrMut } else { K::PtrConst }, tok, x, 0))
            }
            TYPE_GROUP | GROUP if self.t.kind[self.close(self.p) + 1] != b':' || !self.t.joint(self.close(self.p) + 1) => {
                self.p += 1;
                let x = self.inside(Self::ty)?;
                self.want(END_GROUP, "expected the end of the type")?;
                if plus { self.more_bounds(tok, x) } else { Ok(x) }
            }
            b'?' | LIFETIME => {
                let list = self.bounds()?;
                Ok(self.node(K::Dyn, tok, list, 0))
            }
            _ if self.eat_kw(kw::underscore_) => Ok(self.node(K::Infer, tok, 0, 0)),
            _ if self.is_kw(0, kw::for_) => {
                let Some((tok, list)) = self.for_all()? else { return self.err("expected `<`") };
                let x = self.ty_with(plus)?;
                Ok(self.node(K::ForAll, tok, list, x))
            }
            _ if self.eat_kw(kw::impl_) => {
                let list = if plus { self.bounds()? } else { self.one_bound()? };
                Ok(self.node(K::ImplTrait, tok, list, 0))
            }
            // Before 2018 `dyn` was a name like any other.
            _ if self.is_kw(0, kw::dyn_)
                && (matches!(self.k(1), LIFETIME | b'?' | b'(' | b'$' | b'~' | b'[') || self.k(1) == IDENT || self.two(1, b':', b':')) =>
            {
                self.p += 1;
                let list = if plus { self.bounds()? } else { self.one_bound()? };
                Ok(self.node(K::Dyn, tok, list, 0))
            }
            _ if [kw::fn_, kw::unsafe_, kw::extern_].iter().any(|&w| self.is_kw(0, w)) => {
                self.eat_kw(kw::unsafe_);
                if self.eat_kw(kw::extern_) {
                    self.eat(TEXT);
                }
                self.want_kw(kw::fn_, "expected `fn`")?;
                self.want(b'(', "expected `(`")?;
                let params = self.commas(b')', |s| {
                    let attrs = s.attrs(false)?;
                    if let Some(x) = s.dots() {
                        return Ok(x);
                    }
                    let tok = s.tok();
                    // A name says nothing here.
                    let n = s.is_kw(0, kw::mut_) as usize;
                    if s.k(n) == IDENT && s.k(n + 1) == b':' && !s.two(n + 1, b':', b':') {
                        s.p += n + 2;
                    }
                    let ty = match s.dots() {
                        Some(x) => x,
                        None => s.ty()?,
                    };
                    let x = s.node(K::Param, tok, 0, ty);
                    Ok(s.with(attrs, x))
                })?;
                let ret = if self.eat2(b'-', b'>') { self.ty_no_plus()? } else { 0 };
                Ok(self.node(K::FnPtr, tok, params, ret))
            }
            _ if self.is_builtin() => Ok(self.builtin()),
            _ if self.is_path_start() => {
                let x = self.path(false)?;
                if self.k(0) == b'!' && matches!(self.k(1), b'(' | b'[' | b'{') {
                    let open = self.p + 1;
                    self.p = self.close(open) + 1;
                    return Ok(self.call(As::Type, tok, x, open));
                }
                if plus { self.more_bounds(tok, x) } else { Ok(x) }
            }
            _ => self.err("expected a type"),
        }
    }
    fn one_bound(&mut self) -> R<u32> {
        let round = self.eat(b'(');
        let x = self.bound()?;
        if round {
            self.want(b')', "expected `)`")?;
        }
        Ok(self.pack(&[x]))
    }
    /// `Trait + Send` without `dyn`, from the 2015 edition.
    fn more_bounds(&mut self, tok: u32, first: Id) -> R<Id> {
        if self.k(0) != b'+' || self.two(0, b'+', b'=') {
            return Ok(first);
        }
        self.p += 1;
        let rest = self.bounds()?;
        let from = self.stack.len();
        let b = self.node(K::Bound, tok, first, 0);
        self.stack.push(b);
        for k in 0..self.extra[rest as usize] {
            let x = self.extra[(rest + 1 + k) as usize];
            self.stack.push(x);
        }
        let list = self.finish(from);
        Ok(self.node(K::Dyn, tok, list, 0))
    }

    // Patterns.

    fn pattern(&mut self) -> R<Id> {
        let tok = self.tok();
        if self.k(0) == b'|' && !self.two(0, b'|', b'|') {
            self.p += 1;
        }
        let first = self.pattern_no_or()?;
        let more = |s: &Self| s.k(0) == b'|' && !s.two(0, b'|', b'|') && !s.two(0, b'|', b'=');
        if !more(self) {
            return Ok(first);
        }
        let from = self.stack.len();
        self.stack.push(first);
        while more(self) {
            self.p += 1;
            let x = self.pattern_no_or()?;
            self.stack.push(x);
        }
        let list = self.finish(from);
        Ok(self.node(K::Or, tok, list, 0))
    }
    /// An end of a range.
    fn is_bound(&self) -> bool {
        matches!(self.k(0), NUMBER | TEXT | b'-' | GROUP)
            || self.is_path_start()
            || (self.is_kw(0, kw::const_) && self.k(1) == b'{')
            || self.is_kw(0, kw::true_)
    }
    fn pattern_bound(&mut self) -> R<Id> {
        let tok = self.tok();
        if self.eat(b'-') {
            let x = self.pattern_bound()?;
            return Ok(self.node(K::Neg, tok, x, 0));
        }
        if self.eat(GROUP) {
            let x = self.pattern_bound()?;
            self.want(END_GROUP, "expected the end of the pattern")?;
            return Ok(x);
        }
        if matches!(self.k(0), NUMBER | TEXT) || self.is_kw(0, kw::true_) || self.is_kw(0, kw::false_) {
            self.p += 1;
            return Ok(self.node(K::Literal, tok, 0, 0));
        }
        if self.eat_kw(kw::const_) {
            return self.block(tok);
        }
        self.path(true)
    }
    fn pattern_no_or(&mut self) -> R<Id> {
        self.nest()?;
        let x = self.pattern_inner()?;
        self.depth -= 1;
        Ok(x)
    }
    fn pattern_inner(&mut self) -> R<Id> {
        let tok = self.tok();
        let x = match self.k(0) {
            b'&' => {
                let double = self.eat2(b'&', b'&');
                self.p += !double as usize;
                let m = self.eat_kw(kw::mut_);
                let mut x = self.pattern_no_or()?;
                x = self.node(if m { K::RefMutPat } else { K::RefPat }, tok, x, 0);
                return Ok(if double { self.node(K::RefPat, tok, x, 0) } else { x });
            }
            b'(' => {
                self.p += 1;
                let comma = self.t.kind[self.close(self.p - 1) - 1] == b',';
                let list = self.commas(b')', Self::pattern)?;
                let one = self.extra[list as usize] == 1 && !comma;
                if one && self.nodes[self.extra[list as usize + 1] as usize].kind != K::Rest {
                    return Ok(self.extra[list as usize + 1]);
                }
                return Ok(self.node(K::TuplePat, tok, list, 0));
            }
            b'[' => {
                self.p += 1;
                let list = self.commas(b']', Self::pattern)?;
                return Ok(self.node(K::SlicePat, tok, list, 0));
            }
            b'.' if self.eat2(b'.', b'.') => {
                let inclusive = self.dots_equal();
                if !inclusive && !self.is_bound() {
                    return Ok(self.node(K::Rest, tok, 0, 0));
                }
                let y = self.pattern_bound()?;
                return Ok(self.node(if inclusive { K::RangeInclusive } else { K::Range }, tok, 0, y));
            }
            GROUP => {
                self.p += 1;
                let x = self.pattern()?;
                self.want(END_GROUP, "expected the end of the pattern")?;
                x
            }
            _ if self.eat_kw(kw::underscore_) => return Ok(self.node(K::Wild, tok, 0, 0)),
            _ if self.is_kw(0, kw::box_) && self.k(1) == IDENT => {
                self.p += 1;
                let x = self.pattern_no_or()?;
                return Ok(self.node(K::BoxPat, tok, x, 0));
            }
            _ if self.is_kw(0, kw::ref_) || self.is_kw(0, kw::mut_) => return self.binding(),
            _ if self.is_name(0)
                && self.t.whole_at(self.p).is_none()
                && !(self.two(1, b':', b':') || matches!(self.k(1), b'(' | b'{' | b'!') || self.two(1, b'.', b'.')) =>
            {
                return self.binding();
            }
            _ if self.is_bound() || self.is_kw(0, kw::false_) => self.pattern_bound()?,
            _ => return self.err("expected a pattern"),
        };
        if self.eat2(b'.', b'.') {
            let inclusive = self.dots_equal();
            let y = if inclusive || self.is_bound() { self.pattern_bound()? } else { 0 };
            return Ok(self.node(if inclusive { K::RangeInclusive } else { K::Range }, tok, x, y));
        }
        if self.nodes[x as usize].kind != K::Path {
            return Ok(x);
        }
        match self.k(0) {
            b'(' => {
                self.p += 1;
                let list = self.commas(b')', Self::pattern)?;
                Ok(self.node(K::CallPat, tok, x, list))
            }
            b'{' => {
                self.p += 1;
                let list = self.commas(b'}', Self::field_pattern)?;
                Ok(self.node(K::StructPat, tok, x, list))
            }
            b'!' if matches!(self.k(1), b'(' | b'[' | b'{') => {
                let open = self.p + 1;
                self.p = self.close(open) + 1;
                Ok(self.call(As::Pattern, tok, x, open))
            }
            _ => Ok(x),
        }
    }
    /// After `..`: whether this is `..=` or the old `...`. In `1.. =>` it is not.
    fn dots_equal(&mut self) -> bool {
        let y = matches!(self.k(0), b'=' | b'.') && self.t.start[self.p - 1] + 1 == self.t.start[self.p] && !self.two(0, b'=', b'>');
        self.p += y as usize;
        y
    }
    fn binding(&mut self) -> R<Id> {
        let mut form = 0;
        if self.eat_kw(kw::mut_) {
            form |= 2;
        }
        if self.eat_kw(kw::ref_) {
            form |= 1 | (form & 2) << 1;
            form &= !2;
            if self.eat_kw(kw::mut_) {
                form |= 2;
            }
        }
        let tok = self.tok();
        if !self.eat_kw(kw::self_) {
            self.name()?;
        }
        let sub = if self.eat(b'@') { self.pattern_no_or()? } else { 0 };
        Ok(self.node(K::Bind, tok, sub, form))
    }
    fn field_pattern(&mut self) -> R<Id> {
        let attrs = self.attrs(false)?;
        let tok = self.tok();
        let x = if self.eat2(b'.', b'.') {
            self.node(K::Rest, tok, 0, 0)
        } else if matches!(self.k(0), IDENT | NUMBER) && self.k(1) == b':' && !self.two(1, b':', b':') {
            self.p += 2;
            let x = self.pattern()?;
            self.node(K::FieldPat, tok, x, 0)
        } else {
            let y = self.is_kw(0, kw::box_) && self.k(1) == IDENT;
            self.p += y as usize;
            let x = self.binding()?;
            let name = self.nodes[x as usize].tok;
            self.node(K::FieldPat, name, x, 0)
        };
        Ok(self.with(attrs, x))
    }

    // Expressions.

    /// Inside brackets, where `x {` can start a struct again.
    fn inside<T>(&mut self, f: impl FnOnce(&mut Self) -> R<T>) -> R<T> {
        let outer = std::mem::replace(&mut self.no_struct, false);
        let x = f(self)?;
        self.no_struct = outer;
        Ok(x)
    }
    fn expr(&mut self) -> R<Id> {
        self.binary(0)
    }
    fn condition(&mut self) -> R<Id> {
        let outer = std::mem::replace(&mut self.no_struct, true);
        let x = self.expr()?;
        self.no_struct = outer;
        Ok(x)
    }
    /// Whether an expression can start here; for operators whose operand may be missing.
    fn is_expr(&self) -> bool {
        match self.k(0) {
            b':' => self.two(0, b':', b':'),
            b'.' => self.two(0, b'.', b'.'),
            EOF | END_GROUP | b')' | b']' | b'}' | b',' | b';' | b'=' | b'?' | b'>' | b'+' | b'/' | b'^' | b'%' => false,
            b'{' => !self.no_struct,
            IDENT => !matches!(self.t.data[self.p], kw::as_ | kw::else_ | kw::in_ | kw::where_),
            _ => true,
        }
    }
    /// The binary operator here: its kind, strength and length.
    fn operator(&self) -> Option<(K, u8, usize)> {
        let j = self.joint(0);
        let next = if j { self.k(1) } else { 0 };
        let third = if j && self.joint(1) { self.k(2) } else { 0 };
        let assign = (K::AssignOp, ASSIGN, 2);
        Some(match (self.k(0), next) {
            (b'=', b'=') => (K::Eq, COMPARE, 2),
            (b'=', b'>') => return None,
            (b'=', _) => (K::Assign, ASSIGN, 1),
            (b'!', b'=') => (K::Ne, COMPARE, 2),
            (b'<', b'<') if third == b'=' => (K::AssignOp, ASSIGN, 3),
            (b'<', b'<') => (K::Shl, 9, 2),
            (b'<', b'=') => (K::Le, COMPARE, 2),
            (b'<', _) => (K::Lt, COMPARE, 1),
            (b'>', b'>') if third == b'=' => (K::AssignOp, ASSIGN, 3),
            (b'>', b'>') => (K::Shr, 9, 2),
            (b'>', b'=') => (K::Ge, COMPARE, 2),
            (b'>', _) => (K::Gt, COMPARE, 1),
            (b'&', b'&') => (K::And, 4, 2),
            (b'|', b'|') => (K::LogicOr, 3, 2),
            (b'.', b'.') if third == b'=' => (K::RangeInclusive, RANGE, 3),
            (b'.', b'.') => (K::Range, RANGE, 2),
            (b'+' | b'-' | b'*' | b'/' | b'%' | b'&' | b'|' | b'^', b'=') => assign,
            (b'-', b'>') => return None,
            (b'+', _) => (K::Add, 10, 1),
            (b'-', _) => (K::Sub, 10, 1),
            (b'*', _) => (K::Mul, 11, 1),
            (b'/', _) => (K::Div, 11, 1),
            (b'%', _) => (K::Rem, 11, 1),
            (b'&', _) => (K::BitAnd, 8, 1),
            (b'^', _) => (K::BitXor, 7, 1),
            (b'|', _) => (K::BitOr, 6, 1),
            _ => return None,
        })
    }
    /// An expression of operators that bind at least as strongly as `min`.
    fn binary(&mut self, min: u8) -> R<Id> {
        self.nest()?;
        let tok = self.tok();
        let x = if self.two(0, b'.', b'.') {
            self.p += 2;
            let inclusive = self.eat(b'=');
            let y = if self.is_expr() { self.binary(RANGE + 1)? } else { 0 };
            self.node(if inclusive { K::RangeInclusive } else { K::Range }, tok, 0, y)
        } else {
            self.unary()?
        };
        let x = self.binary_after(x, min)?;
        self.depth -= 1;
        Ok(x)
    }
    fn binary_after(&mut self, mut x: Id, min: u8) -> R<Id> {
        loop {
            let tok = self.tok();
            if self.is_kw(0, kw::as_) {
                if min > UNARY {
                    return Ok(x);
                }
                self.p += 1;
                // `1 as $t << 3`: the type is only a name if what follows makes no arguments.
                let at = (self.p, self.nodes.len(), self.extra.len(), self.stack.len(), self.events.len(), self.depth);
                let ty = match self.ty_no_plus() {
                    Err(_) if self.t.kind[at.0] == IDENT && self.t.kind[at.0 + 1] == b'<' => {
                        self.p = at.0 + 1;
                        self.nodes.truncate(at.1);
                        self.extra.truncate(at.2);
                        self.stack.truncate(at.3);
                        self.events.truncate(at.4);
                        self.depth = at.5;
                        let segment = self.node(K::Segment, at.0 as u32, 0, 0);
                        let list = self.pack(&[segment]);
                        self.node(K::Path, at.0 as u32, list, 0)
                    }
                    ty => ty?,
                };
                x = self.node(K::Cast, tok, x, ty);
                continue;
            }
            let Some((kind, strength, len)) = self.operator() else { return Ok(x) };
            if strength < min {
                return Ok(x);
            }
            self.p += len;
            let y = match strength {
                ASSIGN => self.binary(ASSIGN)?,
                RANGE if !self.is_expr() => 0,
                _ => self.binary(strength + 1)?,
            };
            x = self.node(kind, tok, x, y);
            if strength == COMPARE && self.operator().is_some_and(|o| o.1 == COMPARE) {
                return self.err("comparisons cannot be chained");
            }
        }
    }
    fn unary(&mut self) -> R<Id> {
        self.nest()?;
        let tok = self.tok();
        let kind = match self.k(0) {
            b'-' => K::Neg,
            b'!' => K::Not,
            b'*' => K::Deref,
            b'&' => {
                self.p += 1;
                let kind = if self.is_kw(0, kw::raw_) && (self.is_kw(1, kw::const_) || (self.is_kw(1, kw::mut_) && self.k(2) != b'.')) {
                    self.p += 2;
                    if self.is_kw(0, kw::mut_) || self.t.data[self.p - 1] == kw::mut_ { K::RawMut } else { K::RawConst }
                } else if self.eat_kw(kw::mut_) {
                    K::RefMut
                } else {
                    K::Ref
                };
                // `&..` borrows a range, though `..` binds weaker.
                let x = if self.two(0, b'.', b'.') { self.binary(RANGE)? } else { self.unary()? };
                self.depth -= 1;
                return Ok(self.node(kind, tok, x, 0));
            }
            b'#' | DOC => {
                let attrs = self.attrs(false)?;
                if attrs == 0 {
                    return self.err("expected an expression");
                }
                let x = self.unary()?;
                self.depth -= 1;
                return Ok(self.with(attrs, x));
            }
            _ => {
                let x = self.primary()?;
                self.depth -= 1;
                return self.postfix(x);
            }
        };
        self.p += 1;
        // As after `&`.
        let x = if self.two(0, b'.', b'.') { self.binary(RANGE)? } else { self.unary()? };
        self.depth -= 1;
        Ok(self.node(kind, tok, x, 0))
    }
    fn postfix(&mut self, mut x: Id) -> R<Id> {
        loop {
            let tok = self.tok();
            match self.k(0) {
                b'?' => {
                    self.p += 1;
                    x = self.node(K::Try, tok, x, 0);
                }
                b'(' => {
                    self.p += 1;
                    let list = self.commas(b')', Self::expr)?;
                    x = self.node(K::Call, tok, x, list);
                }
                b'[' => {
                    self.p += 1;
                    let y = self.inside(Self::expr)?;
                    self.want(b']', "expected `]`")?;
                    x = self.node(K::Index, tok, x, y);
                }
                b'.' if !self.two(0, b'.', b'.') => {
                    self.p += 1;
                    let tok = self.tok();
                    if self.eat(NUMBER) {
                        let dot = self.t.data[tok as usize];
                        x = self.node(K::FieldOf, tok, x, (dot != 0) as u32);
                        if dot == 2 {
                            x = self.node(K::FieldOf, tok, x, 2);
                        } else if dot == 1 && self.k(0) == NUMBER {
                            // `x.0. 1`: the second dot is part of the number.
                            self.p += 1;
                            x = self.node(K::FieldOf, tok + 1, x, 0);
                        }
                        continue;
                    }
                    if self.eat_kw(kw::await_) {
                        x = self.node(K::Await, tok, x, 0);
                        continue;
                    }
                    self.eat(b'$');
                    if self.eat_kw(kw::match_) || self.is_kw(0, kw::use_) {
                        return self.err("this form is not supported");
                    }
                    self.name()?;
                    let segment = self.segment(true)?;
                    if self.k(0) == b'(' {
                        self.p += 1;
                        let list = self.commas(b')', Self::expr)?;
                        let b = self.pack(&[segment, list]);
                        x = self.node(K::Method, tok, x, b);
                    } else if self.nodes[segment as usize].a != 0 {
                        return self.err("expected `(`");
                    } else {
                        x = self.node(K::FieldOf, tok, x, 0);
                    }
                }
                _ => return Ok(x),
            }
        }
    }
    fn is_closure(&self) -> bool {
        let mut n = 0;
        while self.k(n) == IDENT && matches!(self.t.data[self.p + n], kw::static_ | kw::const_ | kw::async_ | kw::gen_ | kw::move_) && n < 3 {
            n += 1;
        }
        self.k(n) == b'|' || (self.is_kw(n, kw::for_) && self.k(n + 1) == b'<')
    }
    fn closure(&mut self) -> R<Id> {
        let tok = self.tok();
        self.for_all()?;
        let mut q = 0;
        while self.k(0) == IDENT {
            q |= match self.t.data[self.p] {
                kw::static_ => qual::STATIC,
                kw::const_ => qual::CONST,
                kw::async_ => qual::ASYNC,
                kw::gen_ => qual::GEN,
                _ => qual::MOVE,
            };
            self.p += 1;
        }
        let mut params = 0;
        if !self.eat2(b'|', b'|') {
            self.want(b'|', "expected `|`")?;
            params = self.commas(b'|', |s| {
                let attrs = s.attrs(false)?;
                let tok = s.tok();
                let pat = s.pattern_no_or()?;
                let ty = if s.eat(b':') { s.ty()? } else { 0 };
                let x = s.node(K::Param, tok, pat, ty);
                Ok(s.with(attrs, x))
            })?;
        }
        let (ret, body) = if self.eat2(b'-', b'>') { (self.ty_no_plus()?, self.block(0)?) } else { (0, self.binary(0)?) };
        let a = self.pack(&[params, ret, body, q]);
        Ok(self.node(K::Closure, tok, a, 0))
    }
    fn primary(&mut self) -> R<Id> {
        let tok = self.tok();
        match self.k(0) {
            NUMBER | TEXT => {
                self.p += 1;
                Ok(self.node(K::Literal, tok, 0, 0))
            }
            b'(' => {
                self.p += 1;
                self.attrs(true)?;
                let comma = self.t.kind[self.close(tok as usize) - 1] == b',';
                let list = self.commas(b')', Self::expr)?;
                if self.extra[list as usize] == 1 && !comma {
                    let x = self.extra[list as usize + 1];
                    return Ok(self.node(K::Paren, tok, x, 0));
                }
                Ok(self.node(K::TupleExpr, tok, list, 0))
            }
            b'[' => {
                self.p += 1;
                self.attrs(true)?;
                if self.eat(b']') {
                    return Ok(self.node(K::ArrayExpr, tok, 0, 0));
                }
                let from = self.stack.len();
                let x = self.inside(Self::expr)?;
                if self.eat(b';') {
                    let n = self.inside(Self::expr)?;
                    self.want(b']', "expected `]`")?;
                    return Ok(self.node(K::Repeat, tok, x, n));
                }
                self.stack.push(x);
                if self.eat(b',') {
                    let rest = self.commas(b']', Self::expr)?;
                    for k in 0..self.extra[rest as usize] {
                        let x = self.extra[(rest + 1 + k) as usize];
                        self.stack.push(x);
                    }
                } else {
                    self.want(b']', "expected `,`, `;` or `]`")?;
                }
                let list = self.finish(from);
                Ok(self.node(K::ArrayExpr, tok, list, 0))
            }
            GROUP => {
                self.p += 1;
                let x = self.inside(Self::expr)?;
                self.want(END_GROUP, "expected the end of the expression")?;
                Ok(self.node(K::Paren, tok, x, 0))
            }
            b'{' => self.block(0),
            b'|' => self.closure(),
            LIFETIME => {
                self.p += 1;
                self.want(b':', "expected `:`")?;
                match self.k(0) {
                    b'{' => self.block(tok),
                    _ => self.looping(tok + 1)?.map_or_else(|| self.err("expected a loop"), Ok),
                }
            }
            IDENT => self.word(),
            _ if self.is_path_start() => self.path_expr(),
            _ => self.err("expected an expression"),
        }
    }
    fn looping(&mut self, label: u32) -> R<Option<Id>> {
        let tok = self.tok();
        if self.eat_kw(kw::loop_) {
            let body = self.block(0)?;
            return Ok(Some(self.node(K::Loop, tok, body, label)));
        }
        if self.eat_kw(kw::while_) {
            let c = self.condition()?;
            let body = self.block(0)?;
            let a = self.pack(&[c, body, label]);
            return Ok(Some(self.node(K::While, tok, a, 0)));
        }
        if self.is_kw(0, kw::for_) && self.k(1) != b'<' {
            self.p += 1;
            self.eat_kw(kw::await_);
            let pat = self.pattern()?;
            self.want_kw(kw::in_, "expected `in`")?;
            let over = self.condition()?;
            let body = self.block(0)?;
            let a = self.pack(&[pat, over, body, label]);
            return Ok(Some(self.node(K::For, tok, a, 0)));
        }
        Ok(None)
    }
    fn if_expr(&mut self) -> R<Id> {
        let tok = self.tok();
        self.p += 1;
        let c = self.condition()?;
        let yes = self.block(0)?;
        let no = if !self.eat_kw(kw::else_) {
            0
        } else if self.is_kw(0, kw::if_) {
            self.nest()?;
            let x = self.if_expr()?;
            self.depth -= 1;
            x
        } else {
            self.block(0)?
        };
        let a = self.pack(&[c, yes, no]);
        Ok(self.node(K::If, tok, a, 0))
    }
    fn optional(&mut self, kind: K) -> R<Id> {
        let tok = self.tok();
        self.p += 1;
        // `match return { 1 } { .. }`
        let no_struct = std::mem::take(&mut self.no_struct);
        let x = if self.is_expr() { self.binary(0) } else { Ok(0) };
        self.no_struct = no_struct;
        Ok(self.node(kind, tok, x?, 0))
    }
    fn word(&mut self) -> R<Id> {
        let tok = self.tok();
        let w = self.t.data[self.p];
        if (matches!(w, kw::move_ | kw::static_ | kw::const_ | kw::async_) || (w == kw::for_ && self.k(1) == b'<')) && self.is_closure() {
            return self.closure();
        }
        if let Some(x) = self.looping(0)? {
            return Ok(x);
        }
        match w {
            kw::if_ => self.if_expr(),
            kw::match_ => {
                self.p += 1;
                let x = self.condition()?;
                self.want(b'{', "expected `{`")?;
                self.attrs(true)?;
                let from = self.stack.len();
                let outer = std::mem::replace(&mut self.no_struct, false);
                while !self.eat(b'}') {
                    let arm = self.arm()?;
                    self.stack.push(arm);
                }
                self.no_struct = outer;
                let list = self.finish(from);
                Ok(self.node(K::Match, tok, x, list))
            }
            kw::let_ => {
                self.p += 1;
                let pat = self.pattern()?;
                self.want(b'=', "expected `=`")?;
                // `&&` and `||` end the scrutinee.
                let x = self.binary(COMPARE)?;
                Ok(self.node(K::LetCond, tok, pat, x))
            }
            kw::true_ | kw::false_ => {
                self.p += 1;
                Ok(self.node(K::Literal, tok, 0, 0))
            }
            kw::return_ => self.optional(K::Return),
            kw::yield_ if self.k(1) != b':' => self.optional(K::Yield),
            kw::become_ if self.k(1) == IDENT => self.optional(K::Become),
            kw::do_ if self.is_kw(1, kw::yeet_) => {
                self.p += 1;
                self.optional(K::Yeet)
            }
            kw::continue_ => {
                self.p += 1;
                let label = if self.eat(LIFETIME) { self.tok() } else { 0 };
                Ok(self.node(K::Continue, tok, 0, label))
            }
            kw::break_ => {
                self.p += 1;
                let label = if self.k(0) == LIFETIME && self.k(1) != b':' {
                    self.p += 1;
                    self.tok()
                } else {
                    0
                };
                let x = if self.is_expr() { self.binary(0)? } else { 0 };
                Ok(self.node(K::Break, tok, x, label))
            }
            kw::unsafe_ | kw::const_ => {
                self.p += 1;
                self.block(tok)
            }
            // `gen {` is not stable, and `gen` is a name before 2024.
            kw::async_ | kw::try_ if self.k(1) == b'{' || self.is_kw(1, kw::move_) || (w == kw::async_ && self.is_kw(1, kw::gen_)) => {
                self.p += 1;
                self.eat_kw(kw::gen_);
                self.eat_kw(kw::move_);
                self.block(tok)
            }
            kw::underscore_ => {
                self.p += 1;
                Ok(self.node(K::Infer, tok, 0, 0))
            }
            _ if self.is_builtin() && self.is_kw(2, kw::offset_of_) => {
                let (tok, end) = (self.tok(), self.close(self.p + 3));
                self.p += 4;
                let ty = self.ty()?;
                self.p = end + 1;
                Ok(self.node(K::Builtin, tok + 2, ty, tok + 3))
            }
            _ if self.is_builtin() => Ok(self.builtin()),
            _ if self.is_path_start() => self.path_expr(),
            _ => self.err("expected an expression"),
        }
    }
    /// `builtin # name(..)`, or `k#name(..)` in newer versions.
    fn is_builtin(&self) -> bool {
        (self.is_kw(0, kw::builtin_) || self.is_kw(0, kw::k_)) && self.k(1) == b'#' && self.k(2) == IDENT && self.k(3) == b'('
    }
    fn builtin(&mut self) -> Id {
        let tok = self.tok();
        self.p = self.close(self.p + 3) + 1;
        self.node(K::Builtin, tok + 2, 0, tok + 3)
    }
    fn path_expr(&mut self) -> R<Id> {
        let tok = self.tok();
        let path = self.path(true)?;
        match self.k(0) {
            b'!' if matches!(self.k(1), b'(' | b'[' | b'{') => {
                let open = self.p + 1;
                self.p = self.close(open) + 1;
                Ok(self.call(As::Expr, tok, path, open))
            }
            b'{' if !self.no_struct => {
                self.p += 1;
                let list = self.commas(b'}', |s| {
                    let attrs = s.attrs(false)?;
                    let tok = s.tok();
                    let x = if s.eat2(b'.', b'.') {
                        let x = if s.k(0) == b'}' { 0 } else { s.expr()? };
                        s.node(K::Base, tok, x, 0)
                    } else if s.eat(NUMBER) {
                        s.want(b':', "expected `:`")?;
                        let x = s.expr()?;
                        s.node(K::FieldInit, tok, x, 0)
                    } else {
                        s.name()?;
                        let x = if s.eat(b':') { s.expr()? } else { 0 };
                        s.node(K::FieldInit, tok, x, 0)
                    };
                    Ok(s.with(attrs, x))
                })?;
                Ok(self.node(K::StructExpr, tok, path, list))
            }
            _ => Ok(path),
        }
    }
    fn arm(&mut self) -> R<Id> {
        let attrs = self.attrs(false)?;
        let tok = self.tok();
        let pat = self.pattern()?;
        let guard = if self.eat_kw(kw::if_) { self.expr()? } else { 0 };
        if !self.eat2(b'=', b'>') {
            return self.err("expected `=>`");
        }
        let body = self.full_expr(true)?;
        if !self.eat(b',') && self.k(0) != b'}' && !self.is_block_like(body) {
            return self.err("expected `,` or `}`");
        }
        let a = self.pack(&[pat, guard, body]);
        let x = self.node(K::Arm, tok, a, 0);
        Ok(self.with(attrs, x))
    }

    // Statements.

    fn is_block_like(&self, x: Id) -> bool {
        let n = self.nodes[x as usize];
        match n.kind {
            K::With => self.is_block_like(n.b),
            // What a macro got as one expression.
            K::Paren => self.t.kind[n.tok as usize] == GROUP && self.is_block_like(n.a),
            K::MacroCall => self.t.kind[n.b as usize] == b'{',
            k => matches!(k, K::Block | K::If | K::Match | K::While | K::For | K::Loop),
        }
    }
    fn block(&mut self, before: u32) -> R<Id> {
        let tok = self.tok();
        self.want(b'{', "expected `{`")?;
        let end = self.close(tok as usize) as u32;
        let outer = std::mem::replace(&mut self.scope, end);
        let x = self.block_rest(b'}', tok, before)?;
        self.p += 1;
        self.scope = outer;
        Ok(x)
    }
    /// The statements up to the token `end`, which is not read.
    fn block_rest(&mut self, end: u8, tok: u32, before: u32) -> R<Id> {
        self.nest()?;
        let outer = std::mem::replace(&mut self.no_struct, false);
        let inner = self.attrs(true)?;
        let from = self.stack.len();
        while self.k(0) != end {
            if self.eat(b';') {
                continue;
            }
            let attrs = self.attrs(false)?;
            self.item_attrs = attrs;
            let x = self.statement()?;
            let x = self.with(attrs, x);
            self.stack.push(x);
        }
        self.no_struct = outer;
        self.depth -= 1;
        let list = self.finish(from);
        let x = self.node(K::Block, tok, list, before);
        Ok(self.with(inner, x))
    }
    /// An expression that is a statement or the body of a match arm. Something that ends with a
    /// block is one by itself there: `if a {} *b = 1` is two statements.
    fn full_expr(&mut self, in_arm: bool) -> R<Id> {
        if self.two(0, b'.', b'.') || matches!(self.k(0), b'-' | b'!' | b'*' | b'&' | b'#') {
            return self.expr();
        }
        let x = self.primary()?;
        // `m! {} | x` is one expression in an arm, but not as a statement.
        if self.is_block_like(x)
            && !(in_arm && self.nodes[x as usize].kind == K::MacroCall)
            && !(self.k(0) == b'.' && !self.two(0, b'.', b'.'))
            && self.k(0) != b'?'
        {
            return Ok(x);
        }
        let x = self.postfix(x)?;
        self.binary_after(x, 0)
    }
    /// `let` without the `;`; `outer` is 1 for `super let`.
    fn let_statement(&mut self, outer: Id) -> R<Id> {
        let tok = self.tok();
        self.p += 1;
        let pat = self.pattern()?;
        let ty = if self.eat(b':') { self.ty()? } else { 0 };
        let value = if self.eat(b'=') { self.expr()? } else { 0 };
        let other = if self.eat_kw(kw::else_) { self.block(0)? } else { 0 };
        let a = self.pack(&[pat, ty, value, other]);
        Ok(self.node(K::Let, tok, a, outer))
    }
    fn statement(&mut self) -> R<Id> {
        let tok = self.tok();
        // A macro's `$s:stmt` needs no `;` after it.
        let begin = self.p;
        let mut outer = 0;
        if self.is_kw(0, kw::super_) && self.is_kw(1, kw::let_) {
            self.p += 1;
            outer = 1;
        }
        if self.is_kw(0, kw::let_) {
            let x = self.let_statement(outer)?;
            if self.k(0) != EOF && !self.eat(b';') && !self.t.all_at(begin).any(|e| e == self.p) {
                return self.err("expected `;`");
            }
            return Ok(x);
        }
        if self.k(0) == IDENT
            && let Some(x) = self.item(false)?
        {
            return Ok(x);
        }
        // `$do;`, where `$do:expr` is only a macro call: it may make statements too.
        if self.k(0) == GROUP
            && let end = self.close(self.p)
            && matches!(self.t.kind[end - 1], b')' | b']' | b'}')
            && self.t.kind[end + 1] == b';'
        {
            let (p, nodes, extra, events) = (self.p, self.nodes.len(), self.extra.len(), self.events.len());
            self.p += 1;
            if self.is_path_start()
                && let Ok(path) = self.path(true)
                && self.k(0) == b'!'
                && self.p + 1 == self.close(end - 1)
            {
                let open = self.p + 1;
                self.p = end + 2;
                let x = self.call(As::Statements, tok + 1, path, open);
                return Ok(self.node(K::Semi, tok, x, 0));
            }
            self.p = p;
            self.nodes.truncate(nodes);
            self.extra.truncate(extra);
            self.events.truncate(events);
        }
        let mut x = self.full_expr(false)?;
        if self.nodes[x as usize].kind == K::MacroCall
            && let Some(e) = self.events.last_mut()
        {
            // The event of this call; its arguments are not read yet.
            e.what = What::Call(As::Statements);
        }
        if self.eat(b';') || self.t.all_at(begin).any(|e| e == self.p) && !matches!(self.k(0), b'}' | EOF) {
            x = self.node(K::Semi, tok, x, 0);
        } else if !matches!(self.k(0), b'}' | EOF) && !self.is_block_like(x) {
            return self.err("expected `;` or `}`");
        }
        Ok(x)
    }
}
