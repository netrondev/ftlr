//! Resolving the paths of an item, with the generics, locals and items of blocks around them.

use ftl_expand::rules::text_of;
use ftl_syntax::lex::{TEXT, kw};
use ftl_syntax::{As, Kind as K};

use crate::{Def, Res, Resolver, TYPE, To, VALUE};

/// Something that adds names inside a body.
#[derive(Clone, Copy)]
pub enum Rib {
    /// Name, the expansion that wrote it, and number.
    Local(u32, u32, u32),
    Param(u32, u32, u8),
    /// Items of a block.
    Scope(u32),
    /// A macro defined here: its tree and bracket. What it writes sees the locals before it.
    Macro(u32, u32),
    /// The edge of an item, which sees no locals or generics from outside.
    Item,
}

impl Resolver<'_> {
    /// Resolves everything in a crate's items.
    pub fn resolve_crate(&mut self, k: usize) {
        let root = self.defs[self.roots[k] as usize];
        self.tree(root.ast, root.scope);
    }
    fn tree(&mut self, a: u32, scope: u32) {
        let ast = self.ast(a);
        if let Some(root) = self.strip(a, ast.root) {
            self.items(a, ast.nodes[root as usize].a, scope);
        }
    }
    fn items(&mut self, a: u32, list: u32, scope: u32) {
        for &x in self.ast(a).list(list) {
            if let Some(x) = self.strip(a, x) {
                self.item(a, x, scope);
            }
        }
    }
    fn is_item(k: K) -> bool {
        matches!(
            k,
            K::Fn
                | K::Struct
                | K::Union
                | K::Enum
                | K::Trait
                | K::Impl
                | K::TypeAlias
                | K::Const
                | K::Static
                | K::Mod
                | K::Use
                | K::ExternCrate
                | K::ExternBlock
                | K::MacroDef
        )
    }

    fn item(&mut self, a: u32, x: u32, scope: u32) {
        let ast = self.ast(a);
        let n = ast.nodes[x as usize];
        let l = |k: usize| ast.list(n.a)[k];
        let outer = std::mem::replace(&mut self.scope, scope);
        let this = self.this;
        let from = self.ribs.len();
        let def = match self.at(a, x).to() {
            To::Def(d) => d,
            _ => 0,
        };
        // Those inside an impl or trait see its generics.
        let body = self.body;
        if def != 0 {
            self.body = def;
        }
        let member = def != 0 && matches!(self.defs[self.defs[def as usize].parent as usize].kind, K::Impl | K::Trait);
        if !member {
            self.ribs.push(Rib::Item);
        }
        if matches!(n.kind, K::Struct | K::Union | K::Enum | K::Trait | K::Impl) {
            self.this = def;
        }
        match n.kind {
            K::Fn => {
                self.generics(a, l(1));
                self.types(a, l(2));
                self.walk(a, l(3), TYPE);
                if l(4) != 0 {
                    self.params(a, l(2));
                    self.walk(a, l(4), VALUE);
                }
            }
            K::Struct | K::Union => {
                self.generics(a, l(1));
                self.walk(a, l(2), TYPE);
            }
            K::Enum => {
                self.generics(a, l(1));
                self.each(a, l(2), TYPE);
            }
            K::Trait => {
                self.generics(a, l(1));
                self.each(a, l(2), TYPE);
                self.items(a, l(3), scope);
            }
            K::Impl => {
                self.generics(a, l(0));
                self.walk(a, l(1), TYPE);
                self.walk(a, l(2), TYPE);
                self.items(a, l(3), scope);
            }
            K::TypeAlias => {
                self.generics(a, l(1));
                self.each(a, l(2), TYPE);
                self.walk(a, l(3), TYPE);
            }
            K::Const => {
                self.generics(a, l(1));
                self.walk(a, l(2), TYPE);
                self.walk(a, l(3), VALUE);
            }
            K::Static => {
                self.walk(a, l(1), TYPE);
                self.walk(a, l(2), VALUE);
            }
            K::Mod => {
                let inner = self.defs[def as usize].scope;
                // One in a function does not see what that function has.
                let around = std::mem::take(&mut self.ribs);
                if l(1) != 0 {
                    self.items(a, l(1), inner);
                } else if let Some(&b) = self.s.inside.get(&(a, x)) {
                    self.tree(b, inner);
                }
                self.ribs = around;
            }
            K::ExternBlock => self.items(a, n.a, scope),
            K::MacroCall => {
                // Items of a macro's result are where the call is.
                self.ribs.truncate(from);
                if let Some(&b) = self.s.inside.get(&(a, x)) {
                    self.tree(b, scope);
                }
            }
            _ => {}
        }
        self.ribs.truncate(from);
        self.this = this;
        self.body = body;
        self.scope = outer;
        if matches!(n.kind, K::Struct | K::Enum | K::Union)
            && let Some(&b) = self.s.inside.get(&(a, x))
        {
            self.tree(b, scope);
        }
    }

    fn new_local(&mut self, a: u32, tok: u32) -> u32 {
        self.locals.push((a, tok));
        self.locals.len() as u32 - 1
    }
    fn generics(&mut self, a: u32, x: u32) {
        if x == 0 {
            return;
        }
        let n = self.ast(a).nodes[x as usize];
        self.generic_params(a, n.a);
        self.each(a, n.b, TYPE);
    }
    fn generic_params(&mut self, a: u32, list: u32) {
        let ast = self.ast(a);
        for &p in ast.list(list) {
            let Some(p) = self.strip(a, p) else { continue };
            let n = ast.nodes[p as usize];
            let space = match n.kind {
                K::TypeParam => TYPE,
                K::ConstParam => VALUE,
                _ => continue,
            };
            let id = self.new_local(a, n.tok);
            self.set(a, p, Res::new(To::Param(id), 0));
            self.ribs.push(Rib::Param(ast.tokens.data[n.tok as usize], id, space));
        }
        for &p in ast.list(list) {
            let Some(p) = self.strip(a, p) else { continue };
            let n = ast.nodes[p as usize];
            match n.kind {
                K::TypeParam => {
                    self.each(a, n.a, TYPE);
                    self.walk(a, n.b, TYPE);
                }
                K::ConstParam => {
                    self.walk(a, n.a, TYPE);
                    self.const_arg(a, n.b);
                }
                _ => {}
            }
        }
    }
    /// The types of parameters.
    fn types(&mut self, a: u32, list: u32) {
        for &p in self.ast(a).list(list) {
            if let Some(p) = self.strip(a, p) {
                self.walk(a, self.ast(a).nodes[p as usize].b, TYPE);
            }
        }
    }
    /// The names of parameters.
    fn params(&mut self, a: u32, list: u32) {
        let ast = self.ast(a);
        let from = self.ribs.len();
        for &p in ast.list(list) {
            let Some(p) = self.strip(a, p) else { continue };
            let n = ast.nodes[p as usize];
            match n.kind {
                K::SelfParam => {
                    let id = self.new_local(a, n.tok);
                    self.set(a, p, Res::new(To::Local(id), 0));
                    self.ribs.push(Rib::Local(kw::self_, ast.tokens.from(n.tok), id));
                }
                K::Param => self.pattern(a, n.a, from),
                _ => {}
            }
        }
    }

    fn each(&mut self, a: u32, list: u32, space: u8) {
        for &x in self.ast(a).list(list) {
            self.walk(a, x, space);
        }
    }
    fn block(&mut self, a: u32, list: u32) {
        let ast = self.ast(a);
        let (from, outer) = (self.ribs.len(), self.scope);
        if self.has_items(a, list) {
            let krate = self.scopes[outer as usize].krate;
            let inner = self.new_scope(outer, krate, false);
            let parent = self.defs.len() as u32;
            self.define(Def { kind: K::Block, krate, parent: 0, ast: a, node: 0, name: 0, scope: inner, attrs: 0, within: outer });
            self.blocks.insert((a, list), inner);
            self.outer.insert(parent, self.this);
            self.body_of.insert(parent, self.body);
            self.block_items(a, list, inner, parent);
            self.scope = inner;
            self.ribs.push(Rib::Scope(inner));
        }
        for &x in ast.list(list) {
            self.walk(a, x, VALUE);
        }
        self.ribs.truncate(from);
        self.scope = outer;
    }
    /// The tree of a macro call that is a statement.
    fn statements_of(&self, a: u32, x: u32) -> Option<(u32, u32)> {
        let ast = self.ast(a);
        let mut n = ast.nodes[x as usize];
        let mut x = x;
        if n.kind == K::Semi {
            x = self.strip(a, n.a)?;
            n = ast.nodes[x as usize];
        }
        if n.kind != K::MacroCall {
            return None;
        }
        let &b = self.s.inside.get(&(a, x))?;
        let inner = self.ast(b);
        let root = inner.nodes[self.strip(b, inner.root)? as usize];
        (self.s.read_as[b as usize] == As::Statements).then_some((b, root.a))
    }
    fn has_items(&self, a: u32, list: u32) -> bool {
        self.ast(a).list(list).iter().any(|&x| {
            self.strip(a, x).is_some_and(|x| {
                let k = self.ast(a).nodes[x as usize].kind;
                (Self::is_item(k) && k != K::MacroDef) || self.statements_of(a, x).is_some_and(|(b, l)| self.has_items(b, l))
            })
        })
    }
    fn block_items(&mut self, a: u32, list: u32, scope: u32, parent: u32) {
        for &x in self.ast(a).list(list) {
            let attrs = self.attrs(a, x);
            let Some(x) = self.strip(a, x) else { continue };
            if let Some((b, l)) = self.statements_of(a, x) {
                self.block_items(b, l, scope, parent);
            } else if Self::is_item(self.ast(a).nodes[x as usize].kind) {
                self.collect_item(a, x, attrs, scope, parent);
            }
        }
    }

    /// Anything but items and patterns. `space` is what a path here names.
    fn walk(&mut self, a: u32, x: u32, space: u8) {
        if x == 0 {
            return;
        }
        let ast = self.ast(a);
        let n = ast.nodes[x as usize];
        let l = |k: usize| ast.list(n.a)[k];
        let from = self.ribs.len();
        match n.kind {
            K::With => {
                if let Some(y) = self.strip(a, x) {
                    self.walk(a, y, space);
                }
            }
            K::Path => self.path(a, x, space),
            K::MacroCall => self.call(a, x, space),
            k if Self::is_item(k) => {
                if k == K::MacroDef {
                    self.ribs.push(Rib::Macro(a, n.b));
                } else {
                    self.item(a, x, self.scope);
                }
            }

            // Generics and types.
            K::Where => {
                if ast.nodes[n.a as usize].kind != K::Lifetime {
                    self.walk(a, n.a, TYPE);
                    self.each(a, n.b, TYPE);
                }
            }
            K::ForAll => {
                self.generic_params(a, n.a);
                let y = ast.nodes[n.b as usize];
                if y.kind == K::Where {
                    self.walk(a, y.a, TYPE);
                    self.each(a, y.b, TYPE);
                } else {
                    self.walk(a, n.b, space);
                }
                self.ribs.truncate(from);
            }
            K::Bound => self.walk(a, n.a, TYPE),
            K::Fields | K::Tuple | K::TupleType | K::Dyn | K::ImplTrait => self.each(a, n.a, TYPE),
            K::Field => self.walk(a, n.b, TYPE),
            K::Variant => {
                self.walk(a, n.a, TYPE);
                self.walk(a, n.b, VALUE);
            }
            K::Array => {
                self.walk(a, n.a, TYPE);
                self.walk(a, n.b, VALUE);
            }
            K::Slice | K::Ref | K::RefMut | K::PtrConst | K::PtrMut if space == TYPE => self.walk(a, n.a, TYPE),
            K::FnPtr => {
                self.types(a, n.a);
                self.walk(a, n.b, TYPE);
            }

            // Expressions.
            K::Block => self.block(a, n.a),
            K::Call => {
                self.walk(a, n.a, VALUE);
                self.each(a, n.b, VALUE);
            }
            K::Method => {
                let m = ast.list(n.b);
                self.walk(a, n.a, VALUE);
                self.arguments(a, m[0]);
                self.each(a, m[1], VALUE);
            }
            K::Builtin => self.walk(a, n.a, TYPE),
            K::Cast => {
                self.walk(a, n.a, VALUE);
                self.walk(a, n.b, TYPE);
            }
            K::TupleExpr | K::ArrayExpr => self.each(a, n.a, VALUE),
            K::StructExpr => {
                self.path(a, n.a, TYPE);
                for &f in ast.list(n.b) {
                    let Some(f) = self.strip(a, f) else { continue };
                    let g = ast.nodes[f as usize];
                    if g.kind == K::FieldInit && g.a == 0 {
                        let r = self.name(ast.tokens.data[g.tok as usize], VALUE, ast.tokens.from(g.tok));
                        self.found(a, f, g.tok, r);
                    } else {
                        self.walk(a, g.a, VALUE);
                    }
                }
            }
            K::Let => {
                self.walk(a, l(1), TYPE);
                self.walk(a, l(2), VALUE);
                self.walk(a, l(3), VALUE);
                self.pattern(a, l(0), from);
            }
            K::LetCond => {
                self.walk(a, n.b, VALUE);
                self.pattern(a, n.a, from);
            }
            K::If => {
                self.walk(a, l(0), VALUE);
                self.walk(a, l(1), VALUE);
                self.ribs.truncate(from);
                self.walk(a, l(2), VALUE);
            }
            K::While => {
                self.walk(a, l(0), VALUE);
                self.walk(a, l(1), VALUE);
                self.ribs.truncate(from);
            }
            K::For => {
                self.walk(a, l(1), VALUE);
                self.pattern(a, l(0), from);
                self.walk(a, l(2), VALUE);
                self.ribs.truncate(from);
            }
            K::Loop | K::Break => self.walk(a, n.a, VALUE),
            K::Match => {
                self.walk(a, n.a, VALUE);
                self.each(a, n.b, VALUE);
            }
            K::Arm => {
                self.pattern(a, l(0), from);
                self.walk(a, l(1), VALUE);
                self.walk(a, l(2), VALUE);
                self.ribs.truncate(from);
            }
            K::Closure => {
                self.types(a, l(0));
                self.walk(a, l(1), TYPE);
                self.params(a, l(0));
                self.walk(a, l(2), VALUE);
                self.ribs.truncate(from);
            }
            K::Mul
            | K::Div
            | K::Rem
            | K::Add
            | K::Sub
            | K::Shl
            | K::Shr
            | K::BitAnd
            | K::BitXor
            | K::BitOr
            | K::Eq
            | K::Ne
            | K::Lt
            | K::Gt
            | K::Le
            | K::Ge
            | K::And
            | K::LogicOr
            | K::Assign
            | K::AssignOp
            | K::Range
            | K::RangeInclusive
            | K::Index
            | K::Repeat => {
                self.walk(a, n.a, VALUE);
                self.walk(a, n.b, VALUE);
            }
            K::Neg
            | K::Not
            | K::Deref
            | K::Ref
            | K::RefMut
            | K::RawConst
            | K::RawMut
            | K::Try
            | K::Await
            | K::Paren
            | K::Semi
            | K::Return
            | K::Yield
            | K::Become
            | K::Yeet
            | K::FieldOf
            | K::Base => self.walk(a, n.a, VALUE),
            _ => {}
        }
    }
    fn call(&mut self, a: u32, x: u32, space: u8) {
        let Some(&b) = self.s.inside.get(&(a, x)) else { return };
        let inner = self.ast(b);
        let Some(root) = self.strip(b, inner.root) else { return };
        let n = inner.nodes[root as usize];
        match self.s.read_as[b as usize] {
            // Statements of a macro belong to the block that the call is in.
            As::Statements => return inner.list(n.a).iter().for_each(|&y| self.walk(b, y, VALUE)),
            As::Exprs => {}
            _ => return self.walk(b, root, space),
        }
        // Arguments of a built-in macro, where `name = value` is not an assignment.
        let mut names = vec![];
        for &y in inner.list(n.a) {
            let e = inner.nodes[y as usize];
            if e.kind == K::Assign && inner.nodes[e.a as usize].kind == K::Path {
                names.push(inner.tokens.data[inner.nodes[e.a as usize].tok as usize]);
                self.walk(b, e.b, VALUE);
            } else {
                self.walk(b, y, VALUE);
            }
        }
        // The format string comes after the condition.
        let call = self.ast(a);
        let open = call.nodes[x as usize].b as usize;
        let called = call.tokens.data[open - 2];
        let called = self.s.names.get(self.s.built_in_as(self.scopes[self.scope as usize].krate as usize, called).unwrap_or(called));
        if called == "concat" {
            return;
        }
        let first = called.ends_with("assert") as usize;
        // Before 2021, one argument is a message as it is.
        if inner.list(n.a).len() == first + 1
            && matches!(called, "panic" | "unreachable" | "assert")
            && self.s.edition_at(self.scopes[self.scope as usize].krate as usize, a, open as u32 - 2) < 2021
        {
            return;
        }
        if let Some(&y) = inner.list(n.a).get(first) {
            let e = inner.nodes[y as usize];
            if e.kind == K::Literal && inner.tokens.kind[e.tok as usize] == TEXT {
                self.format(a, x, text_of(&self.s.text, inner.tokens.start[e.tok as usize]), inner.tokens.from(e.tok), &names);
            }
        }
    }
    /// The names in `"{name:width$}"`.
    fn format(&mut self, a: u32, x: u32, text: &str, from: u32, names: &[u32]) {
        // `\u{7b}`, or `{\` with the rest on the next line.
        let plain = if text.starts_with('"') && text.contains('\\') { String::from_utf8(ftl_syntax::lex::unescape(text)).ok() } else { None };
        let text = plain.as_deref().unwrap_or(text);
        let b = text.as_bytes();
        let mut k = 0;
        while k < b.len() {
            if b[k] != b'{' || b.get(k + 1) == Some(&b'{') {
                k += 1 + (b[k] == b'{') as usize;
                continue;
            }
            let end = k + text[k..].find('}').unwrap_or(text.len() - k);
            let (name, spec) = text[k + 1..end].split_once(':').unwrap_or((&text[k + 1..end], ""));
            let widths = spec.split('$').rev().skip(1).map(|w| w.rsplit(|c: char| c != '_' && !c.is_alphanumeric()).next().unwrap_or(""));
            // The first `0` of `0width$` is a flag.
            let widths = widths.map(|w| w.strip_prefix('0').unwrap_or(w));
            for name in std::iter::once(name.trim()).chain(widths) {
                if name.is_empty() || name.starts_with(|c: char| c.is_ascii_digit()) {
                    continue;
                }
                // `{type}` is the variable `r#type`.
                let known = match self.s.names.find(name.as_bytes()) {
                    Some(n) if n < kw::underscore_ && ![kw::self_, kw::Self_].contains(&n) => self.s.names.find(format!("r#{name}").as_bytes()).or(Some(n)),
                    n => n,
                };
                if known.is_some_and(|n| names.contains(&n)) {
                    continue;
                }
                let r = match known {
                    Some(kw::Self_) if self.this != 0 => Res::new(To::SelfType(self.this), 0),
                    Some(n) => self.name(n, VALUE, from),
                    None => Res::NONE,
                };
                if r == Res::NONE {
                    let n = self.ast(a).nodes[x as usize];
                    self.error(a, n.tok, &format!("unknown name {name} in a format string of"));
                }
                self.captures.push((a, x, known.unwrap_or(0), r));
            }
            k = end + 1;
        }
    }

    /// `from` is where the names of the whole pattern start: alternatives share theirs.
    fn pattern(&mut self, a: u32, x: u32, from: usize) {
        if x == 0 {
            return;
        }
        let ast = self.ast(a);
        let n = ast.nodes[x as usize];
        match n.kind {
            K::With => {
                if let Some(y) = self.strip(a, x) {
                    self.pattern(a, y, from);
                }
            }
            K::Bind => {
                let (name, ctx) = (ast.tokens.data[n.tok as usize], ast.tokens.from(n.tok));
                let old = self.ribs[from..].iter().find_map(|r| match r {
                    &Rib::Local(m, c, id) if (m, c) == (name, ctx) => Some(id),
                    _ => None,
                });
                if n.a == 0
                    && n.b == 0
                    && old.is_none()
                    && let r = self.item_name(name)
                    && let To::Def(d) = r.to()
                    && matches!(self.defs[d as usize].kind, K::Const | K::Struct | K::Variant | K::Static)
                {
                    return self.set(a, x, r);
                }
                let id = old.unwrap_or_else(|| self.new_local(a, n.tok));
                self.set(a, x, Res::new(To::Local(id), 0));
                if old.is_none() {
                    self.ribs.push(Rib::Local(name, ctx, id));
                }
                self.pattern(a, n.a, from);
            }
            K::Or | K::TuplePat | K::SlicePat => ast.list(n.a).iter().for_each(|&y| self.pattern(a, y, from)),
            K::CallPat | K::StructPat => {
                self.path(a, n.a, if n.kind == K::CallPat { VALUE } else { TYPE });
                ast.list(n.b).iter().for_each(|&y| self.pattern(a, y, from));
            }
            K::FieldPat | K::RefPat | K::RefMutPat | K::BoxPat => self.pattern(a, n.a, from),
            K::MacroCall => {
                if let Some(&b) = self.s.inside.get(&(a, x)) {
                    self.pattern(b, self.ast(b).root, from);
                }
            }
            K::Wild | K::Rest => {}
            _ => self.walk(a, x, VALUE),
        }
    }

    // Paths.

    fn const_arg(&mut self, a: u32, x: u32) {
        let n = self.ast(a).nodes[x as usize];
        // `N` may be a type or a constant.
        if n.kind == K::Path && n.b == 0 && self.ast(a).list(n.a).len() == 1 {
            let (tok, ctx) = (self.ast(a).nodes[self.ast(a).list(n.a)[0] as usize].tok, self.ast(a).tokens.from(n.tok));
            let name = self.ast(a).tokens.data[tok as usize];
            let global = self.ast(a).tokens.kind[n.tok as usize] == b':';
            if !global && self.name(name, TYPE, ctx) == Res::NONE {
                return self.walk(a, x, VALUE);
            }
        }
        self.walk(a, x, TYPE);
    }
    /// The generic arguments of a segment.
    fn arguments(&mut self, a: u32, x: u32) {
        let ast = self.ast(a);
        let n = ast.nodes[x as usize];
        for &g in ast.list(n.a) {
            let m = ast.nodes[g as usize];
            match m.kind {
                K::Assoc => {
                    let ast = self.ast(a);
                    let (name, x) = (ast.nodes[ast.list(m.a)[0] as usize], ast.list(m.a)[1]);
                    // The name itself is one of the trait's.
                    if name.kind == K::Path {
                        let seg = *ast.list(name.a).last().unwrap();
                        self.arguments(a, seg);
                    }
                    if x != 0 { self.const_arg(a, x) } else { self.each(a, m.b, TYPE) }
                }
                _ => self.const_arg(a, g),
            }
        }
        self.walk(a, n.b, TYPE);
    }
    fn found(&mut self, a: u32, x: u32, tok: u32, r: Res) {
        self.paths += 1;
        if r == Res::NONE {
            self.error(a, tok, "cannot find");
        }
        self.set(a, x, r);
    }
    fn path(&mut self, a: u32, x: u32, space: u8) {
        let ast = self.ast(a);
        let n = ast.nodes[x as usize];
        if n.kind != K::Path {
            return self.walk(a, x, space);
        }
        let list = ast.list(n.a);
        let name = |k: usize| ast.tokens.data[ast.nodes[list[k] as usize].tok as usize];
        for &s in list {
            self.arguments(a, s);
        }
        if n.b != 0 {
            let q = ast.nodes[n.b as usize];
            self.walk(a, q.a, TYPE);
            let mut r = Res::new(To::Type, list.len());
            if q.b != 0 {
                self.path(a, q.b, TYPE);
                if let To::Def(d) = self.at(a, q.b).to()
                    && let scope @ 1.. = self.defs[d as usize].scope
                {
                    r = self.member(scope, name(0), if list.len() > 1 { TYPE } else { space }, 0);
                    r = if r == Res::NONE { r } else { Res::new(r.to(), list.len() - 1) };
                }
            }
            return self.found(a, x, n.tok, r);
        }
        let last = list.len() - 1;
        let ctx = ast.tokens.from(ast.nodes[list[0] as usize].tok);
        let krate = self.scopes[self.scope as usize].krate as usize;
        let global = ast.tokens.kind[n.tok as usize] == b':';
        let want = if last == 0 { space } else { TYPE };
        let first = name(0);
        let mut at = if global {
            let old = self.s.crates[krate].unit.edition == 2015;
            let root = self.defs[self.roots[krate] as usize].scope;
            match if old { self.member(root, first, want, self.scope) } else { Res::NONE } {
                Res::NONE => self.krate(krate, first),
                r => r,
            }
        } else if first == kw::Self_ {
            if self.this == 0 { Res::NONE } else { Res::new(To::SelfType(self.this), last) }
        } else if first == kw::self_ && last == 0 && space == VALUE {
            self.name(first, VALUE, ctx)
        } else if let Some(d) = self.special(first, self.scope) {
            Res::new(To::Def(d), 0)
        } else {
            self.name(first, want, ctx)
        };
        // Alone, `str` is the type even where a module `str` is imported.
        if last == 0
            && space == TYPE
            && let To::Def(d) = at.to()
            && matches!(self.defs[d as usize].kind, K::Mod | K::File)
            && let Some(&p) = self.primitives.get(&first)
        {
            at = Res::new(To::Primitive(p), 0);
        }
        let mut k = 1;
        while k <= last {
            let To::Def(d) = at.to() else { break };
            let def = self.defs[d as usize];
            if def.scope == 0 {
                break;
            }
            let next = if name(k) == kw::super_ {
                Res::new(To::Def(self.module_def[self.up(def.scope) as usize]), 0)
            } else {
                self.member(def.scope, name(k), if k == last { space } else { TYPE }, 0)
            };
            if next == Res::NONE {
                if matches!(def.kind, K::Enum | K::Trait) {
                    break;
                }
                // `u8::MAX` where `u8` is also a module.
                at = match self.primitives.get(&first) {
                    Some(&p) if k == 1 => Res::new(To::Primitive(p), 0),
                    _ => Res::NONE,
                };
                if at == Res::NONE {
                    return self.found(a, x, ast.nodes[list[k] as usize].tok, at);
                }
                break;
            }
            at = next;
            k += 1;
        }
        if at != Res::NONE {
            at = Res::new(at.to(), last + 1 - k);
        }
        self.found(a, x, n.tok, at);
    }
    /// A name that stands alone or first in a path.
    fn name(&mut self, name: u32, space: u8, ctx: u32) -> Res {
        let written = ctx;
        let mut ctx = ctx;
        let mut barrier = false;
        for k in (0..self.ribs.len()).rev() {
            match self.ribs[k] {
                Rib::Local(m, c, id) if space == VALUE && !barrier && m == name && c == ctx => return Res::new(To::Local(id), 0),
                Rib::Param(m, id, s) if s == space && !barrier && m == name => return Res::new(To::Param(id), 0),
                Rib::Scope(s) => {
                    let r = self.member(s, name, space, s);
                    if r != Res::NONE {
                        return r;
                    }
                }
                Rib::Macro(a, open) if ctx != 0 => {
                    if let Some((at, under)) = self.s.written_by(ctx)
                        && at == (a, open)
                    {
                        ctx = under;
                    }
                }
                Rib::Item => barrier = true,
                _ => {}
            }
        }
        if name == kw::self_ {
            return Res::NONE;
        }
        let r = self.outside(name, space, self.scopes[self.scope as usize].module);
        if r != Res::NONE { r } else { self.where_written(name, space, written) }
    }
    /// A name that a macro wrote, looked up around the macro's definition.
    fn where_written(&mut self, name: u32, space: u8, ctx: u32) -> Res {
        let mut ctx = ctx;
        while let Some((at, under)) = self.s.written_by(ctx) {
            if let Some(&scope) = self.around.get(&at) {
                let r = self.outside(name, space, scope);
                if r != Res::NONE {
                    return r;
                }
            }
            ctx = under;
        }
        Res::NONE
    }
    /// The same without locals, for patterns.
    fn item_name(&mut self, name: u32) -> Res {
        for k in (0..self.ribs.len()).rev() {
            if let Rib::Scope(s) = self.ribs[k] {
                let r = self.member(s, name, VALUE, s);
                if r != Res::NONE {
                    return r;
                }
            }
        }
        self.outside(name, VALUE, self.scopes[self.scope as usize].module)
    }
}
