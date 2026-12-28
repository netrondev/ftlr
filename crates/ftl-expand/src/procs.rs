//! Procedural macros. Each crate of them is a program (see `tools/proc_macro`) that gets tokens as
//! text and answers with text. A record of such a crate names the program and a file that declares
//! its macros: `#[ftl_proc(derive, 0)] #[macro_export] macro_rules! Serialize { () => {} }`.

use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, Read, Write};
use std::ops::Range;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use ftl_syntax::lex::{DOC, END_GROUP, EOF, GROUP, IDENT, LIFETIME, NUMBER, TEXT, TYPE_GROUP};
use ftl_syntax::{As, Ast, Kind, Node, Tokens};

use crate::rules::{Out, text_of};
use crate::{Place, Session, What};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Sort {
    Bang,
    Derive,
    Attribute,
}

/// What `#[..]` of an item asks for.
pub struct Found {
    /// The tokens of the item with its attributes.
    pub range: (u32, u32),
    /// The item with and without its attributes.
    pub with: u32,
    pub node: u32,
    pub what: Wanted,
}
pub enum Wanted {
    Derive {
        traits: u32,
        packed: bool,
        others: Vec<u32>,
    },
    /// A macro, and the token of its name.
    Attribute(u32, u32),
}

pub struct Server {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    /// The crate whose environment it has.
    krate: usize,
}
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// What is left out when tokens are written down.
#[derive(Default)]
struct Without {
    /// The name's token of an attribute.
    attribute: Option<u32>,
    derives: bool,
    /// Whether `cfg` is taken care of.
    cfg: bool,
    /// Where the attributes of the item itself end, whose conditions are always taken care of.
    own: u32,
}

fn quoted(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' | '\\' => out.extend(['\\', c]),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\0' => out.push_str("\\0"),
            _ => out.push(c),
        }
    }
    out.push('"');
    out
}
/// Text as a raw string literal, which is what `stringify!` makes of documentation.
pub fn raw(s: &str) -> String {
    let b = s.as_bytes();
    let mut n = 0;
    for k in 0..b.len() {
        if b[k] == b'"' {
            n = n.max(1 + b[k + 1..].iter().take_while(|&&c| c == b'#').count());
        }
    }
    let hashes = "#".repeat(n);
    format!("r{hashes}\"{s}\"{hashes}")
}
/// The text of a documentation comment.
pub fn doc_of(text: &str, at: u32) -> &str {
    let s = &text[at as usize..];
    if s.starts_with("//") {
        return s[3..].split('\n').next().unwrap_or("").trim_end_matches('\r');
    }
    let b = s.as_bytes();
    let (mut depth, mut k) = (0, 0);
    while k < b.len() {
        match &b[k..(k + 2).min(b.len())] {
            b"/*" => (depth += 1, k += 2).1,
            b"*/" => (depth -= 1, k += 2).1,
            _ => k += 1,
        }
        if depth == 0 {
            break;
        }
    }
    s.get(3..k.saturating_sub(2)).unwrap_or("")
}
pub fn is_comment(text: &str, at: u32) -> bool {
    text.as_bytes().get(at as usize) == Some(&b'/')
}

/// A function that is a procedural macro.
pub struct Procedural {
    /// `bang`, `attribute` or `derive`.
    pub sort: &'static str,
    /// What the macro is called.
    pub name: String,
    pub function: String,
    /// The attributes that a `#[derive]` reads itself.
    pub helpers: Vec<String>,
}

/// The path of an import, and who sees it.
pub(crate) type Placed = (Vec<u32>, Seen);

/// Who sees an import: `pub use`, `pub(..) use` and `use`.
#[derive(Clone, Copy)]
pub(crate) enum Seen {
    Everywhere,
    InTheCrate,
    Below,
}

impl Session {
    // Which macro a name means.

    /// Notes what the `use` items of a tree bring in.
    pub(crate) fn note_imports(&mut self, a: u32, krate: usize, module: u32) {
        fn walk(ast: &Ast, tree: u32, prefix: &mut Vec<u32>, out: &mut Vec<(Option<u32>, Vec<u32>)>) {
            let n = ast.nodes[tree as usize];
            let before = prefix.len();
            if n.a != 0 {
                prefix.extend(ast.list(ast.nodes[n.a as usize].a).iter().map(|&s| ast.tokens.data[ast.nodes[s as usize].tok as usize]));
            }
            if n.b != 0 {
                ast.list(n.b).iter().for_each(|&x| walk(ast, x, prefix, out));
            } else {
                match ast.tokens.kind[n.tok as usize] {
                    IDENT => out.push((Some(ast.tokens.data[n.tok as usize]), prefix.clone())),
                    b'*' => out.push((None, prefix.clone())),
                    _ => {}
                }
            }
            prefix.truncate(before);
        }
        let ast = &self.asts[a as usize];
        let mut out = vec![];
        // Whether other crates see it.
        let is_public = |vis: u32| vis != 0 && ast.nodes[vis as usize].a == 0;
        let seen_by = |vis: u32| {
            if is_public(vis) {
                Seen::Everywhere
            } else if vis != 0 {
                Seen::InTheCrate
            } else {
                Seen::Below
            }
        };
        // Those that `#[cfg(..)]` leaves out.
        let without: Vec<u32> = ast
            .nodes
            .iter()
            .filter(|n| n.kind == Kind::With && ast.nodes[n.b as usize].kind == Kind::Use && !self.attributes(krate, ast, n.a, |_| {}))
            .map(|n| n.b)
            .collect();
        // The modules in this tree, each after those around it: tokens, and which it is.
        let mut inner: Vec<(u32, u32, u32)> = vec![];
        for e in ast.events.iter().filter(|e| e.what == What::Open) {
            let around = inner.iter().rev().find(|m| m.0 < e.node && e.node < m.1).map_or(module, |m| m.2);
            let id = self.crates[krate].module(around, ast.tokens.data[e.node as usize]);
            inner.push((e.node, ast.tokens.data[e.node as usize + 1], id));
        }
        let module_at = |tok: u32| inner.iter().rev().find(|m| m.0 < tok && tok < m.1).map_or(module, |m| m.2);
        let mut placed = vec![];
        let mut public = vec![];
        for (_, n) in ast.nodes.iter().enumerate().filter(|(x, n)| n.kind == Kind::Use && !without.contains(&(*x as u32))) {
            let from = out.len();
            walk(ast, ast.list(n.a)[1], &mut vec![], &mut out);
            public.resize(from, false);
            public.resize(out.len(), is_public(ast.list(n.a)[0]));
            for (name, path) in &out[from..] {
                placed.push(((module_at(n.tok), name.unwrap_or(0)), (path.clone(), seen_by(ast.list(n.a)[0]))));
            }
        }
        for n in ast.nodes.iter().filter(|n| n.kind == Kind::ExternCrate) {
            let alias = ast.list(n.a)[1];
            if alias != 0 {
                out.push((Some(ast.tokens.data[alias as usize]), vec![ast.tokens.data[n.tok as usize]]));
                public.push(is_public(ast.list(n.a)[0]));
            }
        }
        let defines: Vec<_> = ast.nodes.iter().filter(|n| n.kind == Kind::MacroDef).map(|n| (module_at(n.tok), ast.tokens.data[n.tok as usize])).collect();
        let name_at = |x: u32| ast.nodes[x as usize].tok;
        let files: Vec<_> = ast.events.iter().filter(|e| e.what == What::File).map(|e| name_at(e.node)).collect();
        let files: Vec<_> = files.into_iter().map(|tok| (module_at(tok), ast.tokens.data[tok as usize])).collect();
        self.crates[krate].defines.extend(defines);
        self.crates[krate].files.extend(files);
        for (at, path) in placed {
            self.crates[krate].placed.entry(at).or_default().push(path);
        }
        for ((name, path), public) in out.into_iter().zip(public) {
            match name {
                Some(name) => {
                    if public {
                        self.crates[krate].given.entry(name).or_default().push(path.clone());
                    }
                    if path.len() == 1 || matches!(self.names.get(path[0]), "crate" | "self" | "super") {
                        self.crates[krate].own.insert(name);
                    }
                    // `use self::name`
                    if path.len() > 1 || path.first() != Some(&name) {
                        self.imports.entry((a, name)).or_default().push(path.clone());
                        self.crates[krate].imports.entry(name).or_default().push(path);
                    }
                }
                None => {
                    self.globs.entry(a).or_default().push(path.clone());
                    if public {
                        self.crates[krate].given_globs.push(path.clone());
                    }
                    self.crates[krate].globs.push(path);
                }
            }
        }
    }
    fn is_sort(&self, id: u32, sort: Sort) -> bool {
        self.macros[id as usize].procedural.map_or(Sort::Bang, |p| p.0) == sort
    }
    /// A tree, and those that it is in up to the file: what a macro wrote sees the same names.
    fn around(&self, a: u32) -> impl Iterator<Item = u32> {
        std::iter::successors(Some(a), |a| {
            let &(b, x) = self.outside.get(a)?;
            (self.asts[b as usize].nodes[x as usize].kind != Kind::Mod).then_some(b)
        })
    }
    /// The paths of the `use` items that bring in a name.
    pub(crate) fn imported(&self, a: u32, name: u32) -> Option<&Vec<Vec<u32>>> {
        self.around(a).find_map(|a| self.imports.get(&(a, name)))
    }
    /// The macro that a path means in a crate, and in tree `a` if given.
    pub(crate) fn find_macro(&self, krate: usize, a: Option<u32>, path: &[u32], sort: Sort) -> Option<u32> {
        let mut seen = vec![];
        if let (Some(a), [name]) = (a, path)
            && let Some(paths) = self.imported(a, *name)
            // One path may be for a type, as in `use web::Error; use derive_more::Error;`.
            && let Some(id) = paths.iter().find_map(|p| self.exactly(krate, p, sort)).or_else(|| paths.iter().find_map(|p| self.certain(krate, p, sort))).or_else(|| paths.iter().find_map(|p| self.by_path(krate, p, sort, &mut seen)))
        {
            return Some(id);
        }
        // `use some::module::*;` in the same file.
        if let (Some(a), [name]) = (a, path)
            && let Some(globs) = self.around(a).find_map(|a| self.globs.get(&a))
            && let Some(id) = globs.iter().find_map(|g| self.deep(krate, &[g, &[*name][..]].concat(), sort, &mut vec![]))
        {
            return Some(id);
        }
        self.by_path(krate, path, sort, &mut seen).or_else(|| {
            // What `macro_use` or a prelude may bring in.
            let name = path.last()?;
            let mut deps = self.crates[krate].unit.deps.iter();
            deps.find_map(|d| self.in_crate(d.1, *name, sort, false, &mut vec![]))
        })
    }
    /// The macro that `use` in some module of a crate names so.
    pub(crate) fn brought_in(&self, krate: usize, name: u32) -> Option<u32> {
        self.crates[krate].imports.get(&name)?.iter().find_map(|p| self.by_path(krate, p, Sort::Bang, &mut vec![]))
    }
    pub(crate) fn by_path(&self, krate: usize, path: &[u32], sort: Sort, seen: &mut Vec<(usize, u32)>) -> Option<u32> {
        let &last = path.last()?;
        let to = if path.len() > 1 { self.crate_of(krate, path) } else { krate };
        if let Some(m) = self.certain(krate, path, sort) {
            return Some(m);
        }
        // `$crate::__priv::mem::offset_of!`, where that module has a `pub use core::mem`.
        if path.len() > 2 {
            for p in self.crates[to].seen_from(to == krate).0.get(&path[path.len() - 2]).into_iter().flatten() {
                let from = self.crate_of(to, p);
                if from != to
                    && let Some(m) = self.in_crate(from, last, sort, false, seen)
                {
                    return Some(m);
                }
            }
        }
        self.in_crate(to, last, sort, to == krate, seen).or_else(|| {
            // `module::some_crate::name`, where that module has a `pub use ::some_crate`.
            let before = self.names.get(*path.get(path.len().wrapping_sub(2)).filter(|_| path.len() > 2)?);
            let d = self.crates[to].unit.deps.iter().find(|d| d.0 == before)?.1;
            self.in_crate(d, last, sort, false, seen)
        })
    }
    /// The macro of a path of which every part is known.
    fn certain(&self, krate: usize, path: &[u32], sort: Sort) -> Option<u32> {
        self.exactly(krate, path, sort).or_else(|| if path.len() > 1 { self.deep(krate, path, sort, &mut vec![]) } else { None })
    }
    /// The macro of a path from the root of some crate, if all modules on the way are known.
    pub(crate) fn exactly(&self, krate: usize, path: &[u32], sort: Sort) -> Option<u32> {
        let [first, _, ..] = path else { return None };
        // Another start would need the module that the path is in.
        let is_root = self.names.get(*first).starts_with("$crate")
            || self.names.get(*first) == "crate"
            || self.crates[krate].unit.deps.iter().any(|d| d.0 == self.names.get(*first));
        if is_root { self.macro_path((krate, 0), path, sort, &mut Default::default()) } else { None }
    }
    pub(crate) fn macro_path(&self, from: (usize, u32), path: &[u32], sort: Sort, seen: &mut HashSet<(usize, u32, u32)>) -> Option<u32> {
        let (last, modules) = path.split_last()?;
        if modules.is_empty() {
            // `use name as other;` for a macro defined above it.
            let c = &self.crates[from.0];
            let here = (from.1, *last);
            // Its own is not read yet, and one of that name in another module is not meant.
            if !self.late && c.defines.contains(&here) && !c.defined.contains_key(&here) {
                return None;
            }
            return c
                .defined
                .get(&here)
                .or_else(|| c.macros.get(last))
                .copied()
                .filter(|&m| self.is_sort(m, sort))
                .or_else(|| self.macro_in(from, from, *last, sort, seen));
        }
        let to = self.module_at(from, modules, seen)?;
        self.macro_in(from, to, *last, sort, seen)
    }
    /// Whether module `who` sees an import of module `at`.
    fn sees(&self, who: (usize, u32), at: (usize, u32), seen: Seen) -> bool {
        match seen {
            Seen::Everywhere => true,
            Seen::InTheCrate => who.0 == at.0,
            Seen::Below if who.0 != at.0 => false,
            Seen::Below => {
                let parents = &self.crates[at.0].parents;
                let mut m = who.1;
                while m != at.1 && m != 0 {
                    m = parents[m as usize];
                }
                m == at.1
            }
        }
    }
    /// The macro of a name in a module, as module `who` sees it.
    fn macro_in(&self, who: (usize, u32), (k, m): (usize, u32), name: u32, sort: Sort, seen: &mut HashSet<(usize, u32, u32)>) -> Option<u32> {
        if !seen.insert((k, m, name)) {
            return None;
        }
        let c = &self.crates[k];
        let of = |name: u32| c.placed.get(&(m, name)).into_iter().flatten().filter(|p| self.sees(who, (k, m), p.1)).map(|p| &p.0);
        let of_root = || {
            c.open
                .get(&name)
                .copied()
                .filter(|&x| m == 0 && self.is_sort(x, sort) && (self.macros[x as usize].exported || self.macros[x as usize].procedural.is_some()))
        };
        of(name).find_map(|p| self.macro_path((k, m), p, sort, seen)).or_else(of_root).or_else(|| {
            of(0).find_map(|g| {
                let to = self.module_at((k, m), g, seen)?;
                self.macro_in((k, m), to, name, sort, seen)
            })
        })
    }
    /// The module at the end of a path that starts in a module.
    fn module_at(&self, from: (usize, u32), path: &[u32], seen: &mut HashSet<(usize, u32, u32)>) -> Option<(usize, u32)> {
        let mut at = from;
        for (n, &name) in path.iter().enumerate() {
            let word = self.names.get(name);
            at = match word {
                "self" => at,
                "super" => (at.0, self.crates[at.0].parents[at.1 as usize]),
                "crate" => (at.0, 0),
                _ if word.starts_with("$crate") => (word[6..].parse().ok()?, 0),
                _ => match self.module_in(from, at, name, seen) {
                    Some(m) => m,
                    None if n == 0 && !self.is_to_come(at, name) => (self.crates[at.0].unit.deps.iter().find(|d| d.0 == word)?.1, 0),
                    None => return None,
                },
            };
        }
        Some(at)
    }
    /// Whether a module is in a file that will be read: others of that name are not meant.
    fn is_to_come(&self, (k, m): (usize, u32), name: u32) -> bool {
        !self.late && self.crates[k].files.contains(&(m, name)) && !self.crates[k].modules.contains_key(&(m, name))
    }
    fn module_in(&self, who: (usize, u32), (k, m): (usize, u32), name: u32, seen: &mut HashSet<(usize, u32, u32)>) -> Option<(usize, u32)> {
        let c = &self.crates[k];
        if let Some(&to) = c.modules.get(&(m, name)) {
            return Some((k, to));
        }
        if self.is_to_come((k, m), name) {
            return None;
        }
        if !seen.insert((k, m | 1 << 31, name)) {
            return None;
        }
        let of = |name: u32| c.placed.get(&(m, name)).into_iter().flatten().filter(|p| self.sees(who, (k, m), p.1)).map(|p| &p.0);
        of(name).find_map(|p| self.module_at((k, m), p, seen)).or_else(|| {
            of(0).find_map(|g| {
                let to = self.module_at((k, m), g, seen)?;
                self.module_in((k, m), to, name, seen)
            })
        })
    }
    /// The crate that a path starts in.
    pub(crate) fn crate_of(&self, krate: usize, path: &[u32]) -> usize {
        let first = self.names.get(path[0]);
        if let Some(k) = first.strip_prefix("$crate").and_then(|k| k.parse().ok()) {
            return k;
        }
        if let Some(d) = self.crates[krate].unit.deps.iter().find(|d| d.0 == first) {
            return d.1;
        }
        // `use some_crate as other;`
        if !matches!(first, "crate" | "self" | "super")
            && let Some(p) = self.crates[krate].imports.get(&path[0]).and_then(|p| p.iter().find(|p| p[0] != path[0]))
        {
            return self.crate_of(krate, p);
        }
        krate
    }
    /// `inside` is for a search from crate `k` itself, which also sees what others do not.
    fn in_crate(&self, k: usize, name: u32, sort: Sort, inside: bool, seen: &mut Vec<(usize, u32)>) -> Option<u32> {
        if seen.contains(&(k, name)) || seen.len() > 4000 {
            return None;
        }
        seen.push((k, name));
        let c = &self.crates[k];
        if let Some(&m) = c.open.get(&name).or_else(|| c.macros.get(&name).filter(|_| inside))
            && self.is_sort(m, sort)
        {
            return Some(m);
        }
        // What comes straight from another crate is certain. In `self::encase::ShaderType` the module
        // `encase` may have the name of a crate.
        let (imports, globs) = c.seen_from(inside);
        let all = imports.get(&name).map_or(&[][..], |p| p);
        let is_direct = |p: &&Vec<u32>| self.crate_of(k, p) != k;
        for p in all.iter().filter(is_direct).chain(all.iter().filter(|p| !is_direct(p))) {
            if let Some(m) = self.by_path(k, p, sort, seen) {
                return Some(m);
            }
        }
        for g in globs {
            for to in self.behind(k, g) {
                if let Some(m) = self.in_crate(to, name, sort, false, seen) {
                    return Some(m);
                }
            }
        }
        None
    }
    /// The other crates that a path in crate `k` may lead to: `crate::app::prelude` does where the
    /// root has a `pub use some_app as app`.
    fn behind(&self, k: usize, path: &[u32]) -> Vec<usize> {
        let to = self.crate_of(k, path);
        if to != k {
            return vec![to];
        }
        let own = path.iter().take_while(|&&p| matches!(self.names.get(p), "crate" | "self" | "super")).count();
        let Some(next) = path.get(own).filter(|_| own > 0) else { return vec![] };
        let mut all: Vec<usize> = self.crates[k].imports.get(next).into_iter().flatten().map(|p| self.crate_of(k, p)).filter(|&t| t != k).collect();
        all.dedup();
        all
    }
    /// The crate that a name in crate `k` stands for or comes from, if it is another one.
    fn enter(&self, k: usize, name: u32) -> Option<usize> {
        // `pub use ::some_crate;`
        self.passed_on(k, name).or_else(|| self.crates[k].unit.deps.iter().find(|d| d.0 == self.names.get(name)).map(|d| d.1))
    }
    fn passed_on(&self, k: usize, name: u32) -> Option<usize> {
        // More may come in the crate that is being read.
        let is_done = k + 1 < self.crates.len();
        if is_done && let Some(&r) = self.entered.borrow().get(&(k, name)) {
            return r;
        }
        let (imports, globs) = self.crates[k].seen_from(!is_done);
        let named = imports.get(&name).into_iter().flatten().find_map(|p| self.behind(k, p).first().copied());
        // A crate only passes on what is in others that were read before it.
        let r = named.or_else(|| globs.iter().find_map(|g| self.behind(k, g).into_iter().find_map(|to| self.passed_on(to, name))));
        if is_done {
            self.entered.borrow_mut().insert((k, name), r);
        }
        r
    }
    /// What a path means whose modules are in other crates than the one that it names: `facade::part::name`,
    /// where `facade` has a `pub use inner::*`, and `inner` a `pub use other as part`.
    pub(crate) fn deep(&self, krate: usize, path: &[u32], sort: Sort, seen: &mut Vec<(usize, u32)>) -> Option<u32> {
        let (last, modules) = path.split_last()?;
        let at = self.crate_at(krate, modules, 0);
        if at == krate { None } else { self.in_crate(at, *last, sort, false, seen) }
    }
    /// The crate that the module at the end of a path is in.
    fn crate_at(&self, krate: usize, path: &[u32], depth: u32) -> usize {
        let [first, rest @ ..] = path else { return krate };
        let is_crate = self.crates[krate].unit.deps.iter().any(|d| d.0 == self.names.get(*first));
        let other = |p: &&Vec<u32>| p[0] != *first && self.crate_of(krate, p) != krate;
        let at = if !is_crate
            && depth < 8
            && let Some(p) = self.crates[krate].imports.get(first).and_then(|p| p.iter().find(other))
        {
            // `use icu_provider::prelude::yoke;`
            self.crate_at(krate, p, depth + 1)
        } else {
            match self.crate_of(krate, &[*first]) {
                // `yoke::Yokeable` after `use icu_provider::prelude::*`.
                k if k == krate => self.enter(krate, *first).unwrap_or(krate),
                k => k,
            }
        };
        rest.iter().fold(at, |at, &m| self.enter(at, m).unwrap_or(at))
    }

    // Tokens as text and back.

    /// Writes tokens down, and tells for each identifier and literal which token it was.
    fn write_down(&self, a: u32, krate: usize, t: &Tokens, range: Range<usize>, w: &Without) -> (String, Vec<u32>) {
        let mut out = (String::new(), vec![]);
        let mut k = range.start;
        // Where the variables end that `macro_rules!` put something in the place of.
        let mut open: Vec<usize> = vec![];
        let is_item = w.cfg || w.derives || w.attribute.is_some();
        while k < range.end {
            while open.pop_if(|end| *end <= k).is_some() {
                out.0.push_str("__ftl_close ");
                out.1.push(k as u32 - 1);
            }
            if w.cfg
                && let d = &self.dead[a as usize]
                && let n = d.partition_point(|d| d.0 <= k as u32)
                && n > 0
                && (k as u32) < d[n - 1].1
            {
                k = d[n - 1].1 as usize;
                // The comma goes with a field or variant.
                k += (k < range.end && t.kind[k] == b',') as usize;
                continue;
            }
            if t.kind[k] == b'#' && t.kind[k + 1] == b'[' && k + 1 < range.end {
                let end = t.data[k + 1] as usize + 1;
                let name = if t.kind[k + 2] == IDENT { t.data[k + 2] } else { u32::MAX };
                let is_derive = |p: usize| {
                    let e = Self::path_end(t, p);
                    w.derives && t.kind[e] == b'(' && [self.words.derive, self.words.derive_const].contains(&t.data[e - 1])
                };
                let here = w.attribute.is_some_and(|p| (k..end).contains(&(p as usize)));
                let is_own = (k as u32) < w.own;
                if (w.cfg || here || is_own) && name == self.words.cfg_attr {
                    let mut all = vec![];
                    self.attribute(krate, t, k + 2, &mut |p| all.push(p));
                    for p in all.into_iter().filter(|&p| Some(p as u32) != w.attribute && !is_derive(p)) {
                        out.0.push_str("#[");
                        let mut e = p;
                        while !matches!(t.kind[e], b',' | b']' | b')') {
                            e = if matches!(t.kind[e], b'(' | b'[' | b'{') { t.data[e] as usize + 1 } else { e + 1 };
                        }
                        (p..e).for_each(|p| self.write_token(t, p, &mut out));
                        out.0.push_str("] ");
                    }
                    k = end;
                    continue;
                }
                if ((w.cfg || is_own) && name == self.words.cfg) || Some(k as u32 + 2) == w.attribute || is_derive(k + 2) {
                    k = end;
                    continue;
                }
            }
            // An item is given without what it stands in.
            for to in t.all_at(k).filter(|&to| to < range.end || to == range.end && !is_item) {
                open.push(to);
                out.0.push_str("__ftl_open ");
                out.1.push(k as u32);
            }
            self.write_token(t, k, &mut out);
            k += 1;
        }
        for _ in open {
            out.0.push_str("__ftl_close ");
            out.1.push(range.end as u32 - 1);
        }
        out
    }
    /// Whether the token after `k`, which has `len` bytes in the source, stands right there. In what
    /// macros write, only brackets are close to anything, but not a `]`.
    pub(crate) fn is_near(&self, t: &Tokens, k: usize, len: usize) -> bool {
        let kept = t.from(k as u32) == 0 || matches!(t.kind[k], b'(' | b'[' | b'{' | b')' | b'}');
        kept && k + 1 < t.len() && t.start[k + 1] as usize == t.start[k] as usize + len
    }
    fn write_token(&self, t: &Tokens, k: usize, (s, index): &mut (String, Vec<u32>)) {
        let from = s.len();
        match t.kind[k] {
            EOF => return,
            IDENT => {
                let name = self.names.get(t.data[k]);
                match name.strip_prefix("$crate") {
                    Some(n) => (s.push_str("__ftl_crate"), s.push_str(n)).1,
                    None => {
                        // `r#name` is told from `name` only by macros.
                        if !name.starts_with("r#") && self.text.as_bytes()[(t.start[k] as usize).min(self.text.len())..].starts_with(b"r#") {
                            s.push_str("r#");
                        }
                        s.push_str(name)
                    }
                }
                index.push(k as u32);
            }
            LIFETIME => {
                s.push_str(self.names.get(t.data[k]));
                index.push(k as u32);
            }
            NUMBER | TEXT => {
                if t.kind[k] == TEXT && is_comment(&self.text, t.start[k]) {
                    s.push_str(&quoted(doc_of(&self.text, t.start[k])));
                } else {
                    s.push_str(text_of(&self.text, t.start[k]));
                }
                index.push(k as u32);
            }
            DOC => {
                s.push_str(if t.data[k] == 1 { "#![doc = " } else { "#[doc = " });
                s.push_str(&quoted(doc_of(&self.text, t.start[k])));
                s.push(']');
                index.extend([k as u32; 2]);
            }
            GROUP | TYPE_GROUP => {
                s.push_str("__ftl_open");
                index.push(k as u32);
            }
            END_GROUP => {
                s.push_str("__ftl_close");
                index.push(k as u32);
            }
            c => {
                s.push(c as char);
                if matches!(c, b'{' | b'|') {
                    index.push(k as u32);
                }
                if t.joint(k) && t.kind[k + 1].is_ascii_punctuation() && !matches!(c, b'(' | b')' | b'[' | b']' | b'{' | b'}') {
                    return;
                }
            }
        }
        // Two words or literals never are, whatever the places say.
        let word = |k: usize| matches!(t.kind[k], IDENT | LIFETIME | NUMBER | TEXT);
        let mark = |k: usize| matches!(t.kind[k], EOF | DOC | GROUP | TYPE_GROUP | END_GROUP);
        if mark(k) || k + 1 >= t.len() || mark(k + 1) || word(k) && word(k + 1) || !self.is_near(t, k, s.len() - from) {
            s.push(' ');
        }
    }
    /// Reads what a macro answered. A span says which token of `t` an identifier was.
    fn read_back(
        &mut self,
        (id, krate): (u32, usize),
        (text, spans): (&str, &[u32]),
        t: &Tokens,
        index: &[u32],
        call: u32,
        out: &mut Out,
    ) -> Result<(), String> {
        let base = self.text.len() as u32;
        let made = ftl_syntax::lex::lex(text, base, &mut self.names).map_err(|e| format!("its result has an error: {}", e.what))?;
        self.text.push_str(text);
        self.text.push('\n');
        self.made.push((base, self.text.len() as u32));
        // What the macro itself writes is in the edition of its crate.
        let own = self.crates[self.macros[id as usize].krate as usize].unit.edition;
        self.editions.push((base, own));
        let (open, close) = (self.names.intern(b"__ftl_open"), self.names.intern(b"__ftl_close"));
        let mut spans = spans.iter();
        // Whether each open group is written.
        let mut groups = vec![];
        for k in 0..made.len() {
            let (kind, start, mut data) = (made.kind[k], made.start[k], made.data[k]);
            if kind == EOF {
                break;
            }
            let (mut from, mut edition) = (call, own);
            let mut was = None;
            if matches!(kind, IDENT | LIFETIME | NUMBER | TEXT | b'{' | b'|') {
                let s = *spans.next().ok_or("the macro's program counts tokens in another way")?;
                if s > 0
                    && let Some(&k) = index.get(s as usize - 1)
                {
                    (from, edition) = (t.from(k), self.edition_of(krate, t, k));
                    was = Some(t.kind[k as usize]);
                }
                if self.editions[self.editions.len() - 1].1 != edition {
                    self.editions.push((start, edition));
                }
            }
            if kind == IDENT {
                if data == open {
                    // A name or path needs no group around it.
                    let mut e = k + 1;
                    while made.kind[e] == b':' || made.kind[e] == IDENT && made.data[e] != close && made.data[e] != open {
                        e += 1;
                    }
                    // Nor does an item, or a single token.
                    let group = if was == Some(TYPE_GROUP) { TYPE_GROUP } else { GROUP };
                    let keep = !(made.kind[e] == IDENT && made.data[e] == close) && matches!(was, None | Some(GROUP | TYPE_GROUP));
                    groups.push(keep);
                    if keep {
                        out.push(group, start, 0, call);
                    }
                    continue;
                }
                if data == close {
                    if groups.pop().unwrap_or(false) {
                        out.push(END_GROUP, start, 0, call);
                    }
                    continue;
                }
                if let Some(n) = self.names.get(data).strip_prefix("__ftl_crate") {
                    data = n.parse().ok().and_then(|n: usize| self.crates.get(n)).map_or(data, |c| c.itself);
                }
            }
            out.push(kind, start, data, from);
        }
        self.editions.push((self.text.len() as u32, 0));
        if spans.next().is_some() {
            return Err("the macro's program counts tokens in another way".into());
        }
        Ok(())
    }

    /// The functions of a crate that are procedural macros.
    pub fn procedural_functions(&self, krate: usize) -> Vec<Procedural> {
        let mut all = vec![];
        for a in self.crates[krate].asts.clone() {
            let ast = &self.asts[a as usize];
            for n in
                ast.nodes.iter().filter(|n| n.kind == Kind::With && ast.nodes[n.b as usize].kind == Kind::Fn && !self.is_dead(a, ast.nodes[n.b as usize].tok))
            {
                let t = &ast.tokens;
                let name = self.names.get(t.data[ast.nodes[n.b as usize].tok as usize]).to_string();
                self.attributes(krate, ast, n.a, |k| {
                    let end = Self::path_end(t, k);
                    let function = name.clone();
                    match self.names.get(t.data[end - 1]) {
                        "proc_macro" => all.push(Procedural { sort: "bang", name: name.clone(), function, helpers: vec![] }),
                        "proc_macro_attribute" => all.push(Procedural { sort: "attribute", name: name.clone(), function, helpers: vec![] }),
                        "proc_macro_derive" => {
                            // `(Name, attributes(helper))`
                            let to = t.data[end] as usize;
                            let helpers = (end + 4..to).filter(|&k| t.kind[k] == IDENT).map(|k| self.names.get(t.data[k]).to_string()).collect();
                            all.push(Procedural { sort: "derive", name: self.names.get(t.data[end + 1]).to_string(), function, helpers });
                        }
                        _ => {}
                    }
                });
            }
        }
        all
    }

    // Calls.

    /// Runs the macro. `FTL_MACRO_LOG=FILE` lists the calls there with their times, and keeps what the
    /// ones that fail were given.
    fn ask(&mut self, id: u32, krate: usize, args: &str, item: &str, count: usize) -> Result<(String, Vec<u32>), String> {
        let Some(log) = std::env::var_os("FTL_MACRO_LOG") else { return self.ask_program(id, krate, args, item, count) };
        let m = &self.macros[id as usize];
        let who = format!("{}::{} for {}", self.crates[m.krate as usize].unit.name, m.procedural.unwrap().1, self.crates[krate].unit.name);
        let from = std::time::Instant::now();
        let r = self.ask_program(id, krate, args, item, count);
        let end = r.as_ref().map_or_else(|e| format!("{e}\n--- given\n{args}\n---\n{item}\n---"), |r| format!("{} bytes", r.0.len()));
        // `FTL_MACRO_SHOW=TEXT` keeps what is made of arguments with this text.
        let end = match (&r, std::env::var("FTL_MACRO_SHOW")) {
            (Ok(r), Ok(w)) if args.contains(&w) || item.contains(&w) => format!("{end}\n{}", r.0),
            _ => end,
        };
        let line = format!("{:>9.3} ms {who}, {} bytes -> {end}\n", from.elapsed().as_secs_f64() * 1e3, args.len() + item.len());
        let file = std::fs::OpenOptions::new().append(true).create(true).open(log);
        file.and_then(|mut f| f.write_all(line.as_bytes())).map_err(|e| e.to_string())?;
        r
    }
    fn ask_program(&mut self, id: u32, krate: usize, args: &str, item: &str, count: usize) -> Result<(String, Vec<u32>), String> {
        let m = &self.macros[id as usize];
        let (home, number) = (m.krate as usize, m.procedural.unwrap().1);
        let lost = |e: std::io::Error| format!("the macro's program stopped: {e}");
        if !self.servers.contains_key(&home) {
            let program = self.crates[home].unit.server.clone().ok_or("this macro has no program")?;
            let mut child = Command::new(&program).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().map_err(|e| format!("{}: {e}", program.display()))?;
            let (input, output) = (child.stdin.take().unwrap(), BufReader::new(child.stdout.take().unwrap()));
            self.servers.insert(home, Server { child, input, output, krate: usize::MAX });
        }
        let s = self.servers.get_mut(&home).unwrap();
        let mut same = true;
        let mut answer = || -> std::io::Result<(String, Vec<u32>)> {
            let mut message = vec![];
            if s.krate != krate {
                let unit = &self.crates[krate].unit;
                let env: String = std::iter::once(format!("{}\0", unit.dir)).chain(unit.env.iter().map(|(k, v)| format!("{k}={v}\0"))).collect();
                message.extend(format!("env {}\n{env}", env.len()).bytes());
                s.krate = krate;
            }
            message.extend(format!("call {number} {} {}\n{args}{item}", args.len(), item.len()).bytes());
            s.input.write_all(&message)?;
            s.input.flush()?;
            let mut line = String::new();
            // Macros may print, too.
            while !line.starts_with("=ftlr ") {
                line.clear();
                if s.output.read_line(&mut line)? == 0 {
                    return Err(std::io::ErrorKind::UnexpectedEof.into());
                }
            }
            let sizes: Vec<usize> = line.split_whitespace().skip(1).filter_map(|n| n.parse().ok()).collect();
            // Otherwise a name would be taken for one from elsewhere.
            same = sizes.get(2) == Some(&count);
            let mut text = vec![0; sizes[0]];
            s.output.read_exact(&mut text)?;
            let mut spans = vec![0; sizes[1] * 4];
            s.output.read_exact(&mut spans)?;
            let text = String::from_utf8(text).map_err(|_| std::io::ErrorKind::InvalidData)?;
            Ok((text, spans.as_chunks::<4>().0.iter().map(|b| u32::from_le_bytes(*b)).collect()))
        };
        let r = answer().map_err(lost);
        if r.is_err() {
            self.servers.remove(&home);
        } else if !same {
            return Err("the macro's program counts tokens in another way".into());
        }
        r
    }
    /// `name!(..)`
    pub(crate) fn expand_procedural(&mut self, id: u32, a: u32, open: u32, how: As, place: &Place) -> Result<Option<u32>, String> {
        let t = &self.asts[a as usize].tokens;
        let range = open as usize + 1..t.data[open as usize] as usize;
        let (text, index) = self.write_down(a, place.krate, t, range, &Without::default());
        let (made, spans) = self.ask(id, place.krate, "", &text, index.len())?;
        let mut out = Out::default();
        self.with_tokens(a, |s, t| s.read_back((id, place.krate), (&made, &spans), t, &index, t.from(open - 1), &mut out))?;
        out.t.end(u32::MAX);
        self.parse(out.t, how)
    }
    /// Lends the tokens of a tree while the session changes.
    fn with_tokens<T>(&mut self, a: u32, f: impl FnOnce(&mut Self, &Tokens) -> T) -> T {
        let t = std::mem::take(&mut self.asts[a as usize].tokens);
        let r = f(self, &t);
        self.asts[a as usize].tokens = t;
        r
    }
    /// Adds what a derive makes for an item.
    pub(crate) fn derive_procedural(&mut self, id: u32, a: u32, f: &Found, place: &Place, out: &mut Out) -> Result<(), String> {
        let t = &self.asts[a as usize].tokens;
        let without = Without { attribute: None, derives: true, cfg: true, own: 0 };
        let (text, index) = self.write_down(a, place.krate, t, f.range.0 as usize..f.range.1 as usize, &without);
        let (made, spans) = self.ask(id, place.krate, "", &text, index.len())?;
        self.with_tokens(a, |s, t| s.read_back((id, place.krate), (&made, &spans), t, &index, t.from(f.range.1 - 1), out))
    }
    /// Puts the result of an attribute in the place of its item, which becomes a macro call.
    pub(crate) fn attribute_procedural(&mut self, id: u32, at: u32, a: u32, f: &Found, place: &Place) -> Result<Option<u32>, String> {
        let ast = &self.asts[a as usize];
        let t = &ast.tokens;
        let end = Self::path_end(t, at as usize);
        let args = match t.kind[end] {
            b'(' | b'[' | b'{' => end + 1..t.data[end] as usize,
            _ => end..end,
        };
        let (args, of_args) = self.write_down(a, place.krate, t, args, &Without::default());
        let own = ast.nodes[f.node as usize].tok;
        let without = Without { attribute: Some(at), derives: false, cfg: false, own };
        let (text, mut index) = self.write_down(a, place.krate, t, f.range.0 as usize..f.range.1 as usize, &without);
        // The arguments have the numbers after those of the item.
        index.extend(of_args);
        let is_statement = |n: &Node| matches!(n.kind, Kind::Block) && ast.list(n.a).contains(&f.with);
        let how = if ast.nodes.iter().any(is_statement) { As::Statements } else { As::Items };
        let (made, spans) = self.ask(id, place.krate, &args, &text, index.len())?;
        let mut out = Out::default();
        self.with_tokens(a, |s, t| s.read_back((id, place.krate), (&made, &spans), t, &index, t.from(at), &mut out))?;
        out.t.end(u32::MAX);
        let made = self.parse(out.t, how)?;
        self.asts[a as usize].nodes[f.with as usize].kind = Kind::MacroCall;
        self.asts[a as usize].nodes[f.with as usize].tok = at;
        let dead = &mut self.dead[a as usize];
        dead.retain(|d| d.0 < f.range.0 || d.1 > f.range.1);
        dead.push(f.range);
        dead.sort_unstable();
        Ok(made)
    }
    /// The token after `a::b::c`.
    pub(crate) fn path_end(t: &Tokens, mut k: usize) -> usize {
        while matches!(t.kind[k], IDENT | b':' | b'$') {
            k += 1;
        }
        k
    }
    /// The names of `a::b::c`.
    pub(crate) fn path_at(t: &Tokens, k: usize) -> Vec<u32> {
        (k..Self::path_end(t, k)).filter(|&k| t.kind[k] == IDENT).map(|k| t.data[k]).collect()
    }
}

/// `use` items: the path of each name, by tree and by crate.
impl crate::Crate {
    pub(crate) fn module(&mut self, parent: u32, name: u32) -> u32 {
        let next = self.parents.len() as u32;
        let id = *self.modules.entry((parent, name)).or_insert(next);
        if id == next {
            self.parents.push(parent);
        }
        id
    }
    /// Its imports as the crate itself sees them, or as others do.
    fn seen_from(&self, inside: bool) -> (&Imports<u32>, &[Vec<u32>]) {
        if inside { (&self.imports, &self.globs) } else { (&self.given, &self.given_globs) }
    }
}

pub type Imports<K> = HashMap<K, Vec<Vec<u32>>>;
