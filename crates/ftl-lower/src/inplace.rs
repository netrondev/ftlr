//! Small functions written in place of a call. Much of the standard library is functions that do
//! one thing, such as `<*const T>::cast`, with one copy for each type. It is less work to do that
//! thing where it is needed than to make, optimize and inline all the copies.

use ftl_ir::Value as V;
use ftl_types::tree::{E, Tree};
use ftl_types::ty::*;

use crate::Low;
use crate::body::{F, Place, Val};

/// Expressions in one such function, and in all of them that go into one function.
const SIZE: u32 = 3;
const TOTAL: u32 = 100;
const DEPTH: u32 = 3;

pub mod flag {
    pub const READ: u16 = 1;
    pub const NAKED: u16 = 2;
    pub const TRACKED: u16 = 4;
    pub const INTRINSIC: u16 = 8;
    pub const COLD: u16 = 16;
    pub const NEVER: u16 = 32;
    pub const ALWAYS: u16 = 64;
    pub const HINT: u16 = 128;
    /// Its arithmetic is checked if that of the program is.
    pub const CHECKED: u16 = 256;
}

impl Low<'_> {
    /// Attributes of a function that are asked for again and again, read once.
    pub fn flags(&self, d: u32) -> u16 {
        if self.c.r.defs[d as usize].attrs == 0 && !self.asks_for_checks(d) {
            return flag::READ;
        }
        if let Some(&f) = self.flags.borrow().get(d as usize)
            && f != 0
        {
            return f;
        }
        let f = self.read_flags(d);
        let mut all = self.flags.borrow_mut();
        if all.len() <= d as usize {
            all.resize(self.c.r.defs.len().max(d as usize + 1), 0);
        }
        all[d as usize] = f;
        f
    }
    /// Whether a function of `core`, or a closure in it, has `#[rustc_inherit_overflow_checks]`.
    fn asks_for_checks(&self, d: u32) -> bool {
        let r = &self.c.r;
        let def = r.defs[d as usize];
        let unit = &r.s.crates[def.krate as usize].unit;
        if !r.s.checked || unit.name != "core" || !unit.dir.ends_with("library") || def.kind != ftl_syntax::Kind::Fn {
            return false;
        }
        let Some(name) = r.s.names.find(b"rustc_inherit_overflow_checks") else { return false };
        let ast = r.ast(def.ast);
        let t = &ast.tokens;
        let mut on = false;
        r.s.attributes(def.krate as usize, ast, def.attrs, |k| on |= t.data[k] == name && t.kind[k] == ftl_syntax::lex::IDENT);
        let body = ast.nodes[ast.list(ast.nodes[def.node as usize].a)[4] as usize].tok as usize;
        on || t.kind[body] == b'{' && (body..t.data[body] as usize).any(|k| t.data[k] == name && t.kind[k] == ftl_syntax::lex::IDENT)
    }
    fn read_flags(&self, d: u32) -> u16 {
        use ftl_syntax::lex::IDENT;
        let names = &self.c.r.s.names;
        let def = self.c.r.defs[d as usize];
        let ast = self.c.r.ast(def.ast);
        let t = &ast.tokens;
        let mut f = flag::READ | if self.asks_for_checks(d) { flag::CHECKED } else { 0 };
        self.c.r.s.attributes(def.krate as usize, ast, def.attrs, |mut k| {
            if t.kind[k] == IDENT && t.kind[k + 1] == b'(' && names.get(t.data[k]) == "unsafe" {
                k += 2;
            }
            if t.kind[k] != IDENT {
                return;
            }
            f |= match names.get(t.data[k]) {
                "naked" => flag::NAKED,
                "track_caller" => flag::TRACKED,
                "rustc_intrinsic" => flag::INTRINSIC,
                "cold" => flag::COLD,
                "inline" => match t.kind[k + 1] {
                    b'(' if names.get(t.data[k + 2]) == "never" => flag::NEVER,
                    b'(' if names.get(t.data[k + 2]) == "always" => flag::ALWAYS,
                    _ => flag::HINT,
                },
                _ => 0,
            };
        });
        f
    }
    /// What `#[inline]` and `#[cold]` ask for.
    pub fn inline_of(&self, d: u32) -> ftl_ir::Inline {
        match self.flags(d) {
            f if f & flag::NEVER != 0 => ftl_ir::Inline::Never,
            f if f & flag::ALWAYS != 0 => ftl_ir::Inline::Always,
            f if f & flag::COLD != 0 => ftl_ir::Inline::Never,
            f if f & flag::HINT != 0 => ftl_ir::Inline::Hint,
            _ => ftl_ir::Inline::Auto,
        }
    }
    /// The number of expressions of a function that has no way out other than its end.
    fn small(&mut self, d: u32) -> Option<u32> {
        if let Some(&s) = self.small.get(&d) {
            return s;
        }
        let ok = self.has_body(d) && !self.lacks(d) && d != self.c.lang.drop_glue && self.flags(d) & (flag::NEVER | flag::COLD) == 0;
        let s = if ok { size(&self.c.tree(d)) } else { None };
        self.small.insert(d, s);
        s
    }
}

fn size(t: &Tree) -> Option<u32> {
    if !t.problems.is_empty() || t.exprs.len() > 12 * SIZE as usize || t.ret == NEVER {
        return None;
    }
    let mut n = 0;
    for e in &t.exprs {
        n += match &e.e {
            E::Fn | E::Local(_) | E::Block(..) | E::Never(_) => 0,
            E::Int(_)
            | E::Str(_)
            | E::Bytes(_)
            | E::Param(_)
            | E::Const(..)
            | E::Ahead(_)
            | E::Static(_)
            | E::Field(..)
            | E::Deref(_)
            | E::Ref(..)
            | E::Raw(..) => 1,
            E::Adt(..) | E::Tuple(_) | E::Call(..) | E::CallTrait(..) | E::Index(..) | E::OverIndex(..) | E::OverDeref(_) => 1,
            E::Neg(_) | E::Not(_) | E::Bin(..) | E::And(..) | E::Or(..) | E::Assign(..) | E::AssignOp(..) | E::Cast(_) | E::Coerce(_) | E::OffsetOf(..) => 1,
            E::If(..) | E::Let(..) => 2,
            E::Match(_, arms) => 2 * arms.len() as u32,
            _ => return None,
        };
    }
    (n <= SIZE).then_some(n)
}

impl F<'_, '_> {
    pub fn fits_here(&mut self, d: u32) -> bool {
        self.nested < DEPTH && !self.l.allocators.contains(&d) && self.l.small(d).is_some_and(|n| self.added + n <= TOTAL)
    }
    /// The body of a function with these arguments.
    pub fn in_place(&mut self, d: u32, args: List, vals: Vec<(Val, Ty)>, to: Option<V>, caller: Option<V>) -> Val {
        let tree = self.l.c.tree(d);
        self.added += self.l.small(d).unwrap_or(0);
        self.nested += 1;
        let edition = self.l.c.r.s.crates[self.l.c.r.defs[d as usize].krate as usize].unit.edition;
        let depth = self.scopes.len();
        self.scopes.push(vec![]);
        let old = (
            std::mem::replace(&mut self.tree, tree.clone()),
            std::mem::replace(&mut self.args, args),
            std::mem::take(&mut self.locals),
            std::mem::replace(&mut self.temps, depth),
            std::mem::replace(&mut self.block, depth),
            self.inside.take(),
            std::mem::replace(&mut self.edition, edition),
            std::mem::replace(&mut self.caller, caller),
            std::mem::replace(&mut self.here, u32::MAX),
        );
        let mut places = vec![];
        for (&(p, t), (v, _)) in tree.params.iter().zip(vals) {
            let t = self.mono(t);
            let addr = self.in_memory(v, t);
            let var = self.variable(addr, t);
            if let Some(v) = var {
                self.set_flags(v, &[], true);
                self.own(depth, v);
            }
            places.push((p, Place { addr, meta: None, ty: t, path: var.map(|v| (v, vec![])) }));
        }
        places.into_iter().for_each(|(p, place)| self.bind_param(depth, p, place));
        let v = self.scope(|s| s.all_of(tree.root, to));
        self.end_scope(depth);
        (self.tree, self.args, self.locals, self.temps, self.block, self.inside, self.edition, self.caller, self.here) = old;
        self.nested -= 1;
        v
    }
}
