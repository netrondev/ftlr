//! Types as text, in the form that `rustc-names` writes too.

use std::fmt::Write;

use ftl_resolve::PRIMITIVES;
use ftl_syntax::Kind as K;

use crate::infer::Need;
use crate::items::Cx;
use crate::ty::*;

impl Cx<'_> {
    pub fn show(&self, t: Ty) -> String {
        let mut s = String::new();
        self.write(&mut s, t);
        s
    }
    /// What `type_name` gives: with the modules, and without arguments that are the default.
    pub fn full_name(&mut self, t: Ty) -> String {
        let mut o = String::new();
        self.write_full(&mut o, t);
        o
    }
    /// The path of a function, without arguments, or of the function that a closure is in.
    pub fn path_name(&mut self, d: u32) -> String {
        let mut o = String::new();
        self.full_path(&mut o, d, &[]);
        o
    }
    fn full_list(&mut self, o: &mut String, l: &[Ty]) {
        for (k, &t) in l.iter().enumerate() {
            if k > 0 {
                o.push_str(", ");
            }
            self.write_part(o, k, t);
        }
    }
    /// Writes a part of a type, at a place as `binds.rs` counts them.
    fn write_part(&mut self, o: &mut String, at: impl std::fmt::Display, t: Ty) {
        let lengths: Vec<usize> = self.around.iter().map(|b| b.1.len()).collect();
        for b in &mut self.around {
            write!(b.1, "{at}.").unwrap();
        }
        self.write_full(o, t);
        for (b, n) in self.around.iter_mut().zip(lengths) {
            b.1.truncate(n);
        }
    }
    /// Writes something with the lifetimes that it binds.
    fn write_binding(&mut self, binds: Binds, f: impl FnOnce(&mut Self)) {
        self.around.push((binds, String::new()));
        f(self);
        self.around.pop();
    }
    /// The path of an item, with the arguments of its impl or trait.
    fn full_path(&mut self, o: &mut String, d: u32, args: &[Ty]) {
        let mut def = self.r.defs[d as usize];
        if self.r.defs[def.parent as usize].kind == K::Block && def.parent != 0 {
            // In a function: that is part of the path.
            if let Some(&f) = self.r.body_of.get(&def.parent).filter(|&&f| f != 0) {
                self.full_path(o, f, &[]);
                o.push_str("::");
                o.push_str(self.name(d));
                return;
            }
            def.parent = 0;
        }
        let p = def.parent;
        let up = self.r.defs[p as usize];
        if p == 0 || p == d || (def.kind == K::File && up.krate != def.krate) || self.r.roots[def.krate as usize] == d {
            o.push_str(&self.r.s.crates[def.krate as usize].unit.name);
            return;
        }
        if up.kind == K::Impl {
            let i = self.implementation(p);
            let l = self.t.list(args);
            // Without arguments, the generics are shown as they are.
            let this = if args.is_empty() { i.this } else { self.t.subst(i.this, l) };
            match i.of {
                Some((tr, more)) => {
                    let more = if args.is_empty() { more } else { self.t.subst_list(more, l) };
                    let more = self.t.get(more)[1..].to_vec();
                    o.push('<');
                    self.write_full(o, this);
                    o.push_str(" as ");
                    self.full_path(o, tr, &[]);
                    self.full_args(o, tr, &more);
                    o.push('>');
                }
                None => self.write_full(o, this),
            }
        } else {
            self.full_path(o, p, args);
        }
        o.push_str("::");
        o.push_str(self.name(d));
    }
    fn full_args(&mut self, o: &mut String, d: u32, args: &[Ty]) {
        let g = self.generics(d);
        let own = g.own.len().min(args.len());
        let from = args.len() - own;
        let mut n = args.len();
        while n > from && g.own[n - 1 - from].default != 0 && self.default(d, &g.own[n - 1 - from], &args[..n - 1]) == args[n - 1] {
            n -= 1;
        }
        let lifetimes = self.lifetimes(d);
        if n > from || lifetimes > 0 {
            o.push('<');
            o.push_str(&vec!["'_"; lifetimes].join(", "));
            if n > from && lifetimes > 0 {
                o.push_str(", ");
            }
            self.full_list(o, &args[from..n]);
            o.push('>');
        }
    }
    /// How many lifetimes a type or trait has as parameters.
    pub(crate) fn lifetimes(&self, d: u32) -> usize {
        let def = self.r.defs[d as usize];
        if !matches!(def.kind, K::Struct | K::Union | K::Enum | K::Trait) {
            return 0;
        }
        let (ast, x) = (self.r.ast(def.ast), self.generics_node(d));
        let all = if x == 0 { &[][..] } else { ast.list(ast.nodes[x as usize].a) };
        all.iter().filter_map(|&p| self.r.strip(def.ast, p)).filter(|&p| ast.nodes[p as usize].kind == K::LifetimeParam).count()
    }
    fn write_full(&mut self, o: &mut String, t: Ty) {
        match self.t.kind(t) {
            Kind::Adt(d, l) | Kind::FnDef(d, l) => {
                let l = self.t.get(l).to_vec();
                let (up, function) = (self.r.defs[d as usize].parent, matches!(self.t.kind(t), Kind::FnDef(..)));
                if function && self.r.defs[up as usize].kind == K::Trait && !l.is_empty() {
                    let n = self.generics(up).own.len().min(l.len() - 1);
                    o.push('<');
                    self.write_full(o, l[0]);
                    o.push_str(" as ");
                    self.full_path(o, up, &[]);
                    self.full_args(o, up, &l[1..=n]);
                    o.push_str(">::");
                    o.push_str(self.name(d));
                    self.full_args(o, d, &l[n + 1..]);
                    return;
                }
                self.full_path(o, d, &l);
                self.full_args(o, d, &l);
                if function && matches!(self.r.defs[d as usize].kind, K::Struct | K::Variant) {
                    o.push_str("::{{constructor}}");
                }
            }
            Kind::Foreign(d) => self.full_path(o, d, &[]),
            Kind::Ref(m, t) => {
                let bound = self.around.iter().any(|(b, at)| self.is_bound(*b, at));
                o.push_str(if bound { "&'_ " } else { "&" });
                o.push_str(if m { "mut " } else { "" });
                self.write_part(o, 'r', t);
            }
            Kind::Ptr(m, t) => {
                o.push_str(if m { "*mut " } else { "*const " });
                self.write_part(o, 'p', t);
            }
            Kind::Slice(t) => {
                o.push('[');
                self.write_part(o, 'p', t);
                o.push(']');
            }
            Kind::Array(t, n) => {
                o.push('[');
                self.write_part(o, 'p', t);
                o.push_str("; ");
                self.write_full(o, n);
                o.push(']');
            }
            Kind::Tuple(l) => {
                let l = self.t.get(l).to_vec();
                o.push('(');
                self.full_list(o, &l);
                o.push_str(if l.len() == 1 { ",)" } else { ")" });
            }
            Kind::FnPtr(l, c, binds) => {
                if c {
                    o.push_str("extern \"C\" ");
                }
                let l = self.t.get(l).to_vec();
                let (ret, from) = l.split_last().unwrap();
                o.push_str("fn(");
                self.write_binding(binds, |s| {
                    s.full_list(o, from);
                    o.push(')');
                    if *ret != UNIT {
                        o.push_str(" -> ");
                        s.write_part(o, from.len(), *ret);
                    }
                });
            }
            Kind::Dyn(d, own, rest, binds) => self.write_binding(binds, |s| s.write_dyn(o, d, own, rest)),
            Kind::Closure(n, _) => {
                let d = self.closures[n as usize].owner;
                self.full_path(o, d, &[]);
                o.push_str("::{{closure}}");
            }
            Kind::Pat(t, _) => self.write_full(o, t),
            Kind::Param(..) => o.push('_'),
            _ => self.write(o, t),
        }
    }
    fn write_dyn(&mut self, o: &mut String, d: u32, own: List, rest: List) {
        let (own, rest) = (self.t.get(own).to_vec(), self.t.get(rest).to_vec());
        o.push_str("dyn ");
        self.full_path(o, d, &[]);
        let (mut args, mut autos) = (String::new(), vec![]);
        let lang = &self.lang;
        let call = own.len() == 1 && [lang.call, lang.call_mut, lang.fn_once].contains(&d);
        if call && let Kind::Tuple(l) = self.t.kind(own[0]) {
            let l = self.t.get(l).to_vec();
            o.push('(');
            self.full_list(o, &l);
            o.push(')');
        } else {
            args = vec!["'_"; self.lifetimes(d)].join(", ");
            if !args.is_empty() && !own.is_empty() {
                args.push_str(", ");
            }
            self.full_list(&mut args, &own);
        }
        for p in rest.chunks(2) {
            let Kind::Name(n) = self.t.kind(p[0]) else { continue };
            if self.autos.get(n as usize).is_some_and(|a| *a) {
                autos.push(n);
                continue;
            }
            if call {
                if p[1] != UNIT {
                    o.push_str(" -> ");
                    self.write_part(o, '=', p[1]);
                }
                continue;
            }
            let name = self.name(n).to_string();
            write!(args, "{}{name} = ", if args.is_empty() { "" } else { ", " }).unwrap();
            let at = self.r.defs[n as usize].name;
            self.write_part(&mut args, format_args!("={at}"), p[1]);
        }
        if !args.is_empty() {
            write!(o, "<{args}>").unwrap();
        }
        for d in autos {
            o.push_str(" + ");
            self.full_path(o, d, &[]);
        }
    }
    /// What does not hold: `the trait bound `T: Trait<A>` does not hold`.
    pub fn show_need(&mut self, w: Need) -> String {
        let (d, l, t) = match w {
            Need::Trait(d, l) => (d, l, None),
            Need::Equal(d, l, t) => (d, l, Some(t)),
        };
        let l = self.resolve_list(l);
        let l: Vec<String> = self.t.get(l).iter().map(|&t| self.show(t)).collect();
        let Some(t) = t.map(|t| self.resolve(t)) else {
            let more = if l.len() > 1 { format!("<{}>", l[1..].join(", ")) } else { String::new() };
            return format!("`{}: {}{more}` does not hold", l[0], self.name(d));
        };
        let of = self.r.defs[d as usize].parent;
        format!("`<{} as {}>::{}` is not `{}`", l[0], self.name(of), self.name(d), self.show(t))
    }
    pub(crate) fn name(&self, d: u32) -> &str {
        self.r.s.names.get(self.r.defs[d as usize].name).trim_start_matches("r#")
    }
    fn write(&self, o: &mut String, t: Ty) {
        let list = |o: &mut String, l: List| {
            for (k, &t) in self.t.get(l).iter().enumerate() {
                if k > 0 {
                    o.push_str(", ");
                }
                self.write(o, t);
            }
        };
        match self.t.kind(t) {
            Kind::Error => o.push_str("ERROR"),
            Kind::Never => o.push('!'),
            Kind::Prim(p) => o.push_str(PRIMITIVES[p as usize]),
            Kind::Adt(d, l) => {
                o.push_str(self.name(d));
                if l.1 > 0 {
                    o.push('<');
                    list(o, l);
                    o.push('>');
                }
            }
            Kind::Ref(m, t) => {
                o.push_str(if m { "&mut " } else { "&" });
                self.write(o, t);
            }
            Kind::Ptr(m, t) => {
                o.push_str(if m { "*mut " } else { "*const " });
                self.write(o, t);
            }
            Kind::Slice(t) => {
                o.push('[');
                self.write(o, t);
                o.push(']');
            }
            Kind::Array(t, n) => {
                o.push('[');
                self.write(o, t);
                o.push_str("; ");
                self.write(o, n);
                o.push(']');
            }
            Kind::Tuple(l) => {
                o.push('(');
                list(o, l);
                o.push(')');
            }
            Kind::FnDef(d, _) => write!(o, "fn {}", self.name(d)).unwrap(),
            Kind::FnPtr(l, c, _) => {
                if c {
                    o.push_str("extern \"C\" ");
                }
                o.push_str("fn(");
                list(o, l);
                o.push(')');
            }
            Kind::Closure(n, l) | Kind::Opaque(n, l) | Kind::Dyn(n, _, l, _) if std::env::var("FTL_TYPES").is_ok_and(|v| v == "full") => {
                write!(
                    o,
                    "{}{n}[",
                    if let Kind::Dyn(..) = self.t.kind(t) {
                        "dyn "
                    } else if let Kind::Opaque(..) = self.t.kind(t) {
                        "impl "
                    } else {
                        "closure"
                    }
                )
                .unwrap();
                list(o, l);
                o.push(']');
                if let Kind::Closure(n, _) = self.t.kind(t) {
                    let c = &self.closures[n as usize];
                    write!(o, "@{}", self.name(c.owner)).unwrap();
                }
            }
            Kind::Closure(..) => o.push_str("closure"),
            Kind::Dyn(d, ..) => write!(o, "dyn {}", self.name(d)).unwrap(),
            Kind::Param(_, id) => match id {
                _ if id >> 27 != 0 => o.push_str("impl"),
                _ if id >> 26 != 0 => o.push_str("Self"),
                _ => {
                    let (a, tok) = self.r.locals[id as usize];
                    o.push_str(self.r.s.names.get(self.r.ast(a).tokens.data[tok as usize]));
                }
            },
            Kind::Assoc(d, l) => {
                o.push('<');
                self.write(o, self.t.at(l, 0));
                write!(o, ">::{}", self.name(d)).unwrap();
            }
            Kind::Opaque(..) => o.push_str("opaque"),
            Kind::Pat(t, _) => self.write(o, t),
            Kind::Foreign(d) => o.push_str(self.name(d)),
            Kind::Var(_) => o.push_str("VAR"),
            Kind::Const(v) => write!(o, "{v}").unwrap(),
            Kind::Wide(lo, hi) => write!(o, "{}", (hi as u128) << 64 | lo as u128).unwrap(),
            Kind::Unknown | Kind::Anon(..) | Kind::Name(_) => o.push('_'),
        }
    }
}
