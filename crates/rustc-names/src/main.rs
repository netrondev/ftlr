//! Runs as rustc and writes what each path of the crate means to `$NAMES_OUT`, to check
//! `ftl-resolve`: the place of the path's last resolved segment, and the thing that it names.
//! With `$NAMES_TYPES` set, it writes the type of each local and the method of each call instead,
//! to check `ftl-types`.

#![feature(rustc_private)]

extern crate rustc_driver;
extern crate rustc_hir;
extern crate rustc_interface;
extern crate rustc_middle;
extern crate rustc_span;

use std::collections::BTreeSet;

use rustc_hir::def::{DefKind, Res};
use rustc_hir::def_id::DefId;
use rustc_hir::intravisit::{self, Visitor};
use rustc_hir::{BodyId, Expr, ExprKind, HirId, Node, Pat, PatKind, Path, QPath};
use rustc_middle::hir::nested_filter;
use rustc_middle::ty::{self, AliasTyKind, GenericArg, GenericArgKind, Ty, TyCtxt, TypeckResults};
use rustc_span::{FileName, RemapPathScopeComponents, Span};

struct Names<'tcx> {
    tcx: TyCtxt<'tcx>,
    out: BTreeSet<String>,
}

impl Names<'_> {
    fn file(&self, span: Span) -> String {
        let f = self.tcx.sess.source_map().lookup_source_file(span.lo());
        match &f.name {
            FileName::Real(r) => r.path(RemapPathScopeComponents::DIAGNOSTICS).display().to_string(),
            _ => "?".into(),
        }
    }
    fn place(&self, span: Span) -> String {
        let f = self.tcx.sess.source_map().lookup_byte_offset(span.lo());
        // Offsets of the file as it is on disk.
        format!("{}:{}", self.file(span), f.sf.original_relative_byte_pos(span.lo()).0)
    }
    fn def(&self, id: DefId) -> String {
        let name = self.tcx.opt_item_name(id).map_or("?".to_string(), |n| n.to_string());
        match self.tcx.def_ident_span(id) {
            Some(s) => format!("def {name} {}", self.file(s)),
            None => format!("def {name} {}", self.file(self.tcx.def_span(id))),
        }
    }
    fn res(&self, res: Res) -> Option<String> {
        Some(match res {
            Res::Def(DefKind::TyParam | DefKind::ConstParam, id) => format!("param {}", self.tcx.item_name(id)),
            Res::Def(DefKind::Ctor(..), id) => {
                let of = self.tcx.parent(id);
                self.def(of)
            }
            Res::Def(DefKind::Mod, id) if id.is_crate_root() => format!("crate {}", self.tcx.crate_name(id.krate)),
            Res::Def(_, id) => self.def(id),
            Res::PrimTy(p) => format!("prim {}", p.name_str()),
            Res::SelfTyParam { .. } | Res::SelfTyAlias { .. } | Res::SelfCtor(_) => "self".into(),
            Res::Local(id) => match self.tcx.hir_node(id) {
                Node::Pat(p) if let PatKind::Binding(_, _, name, _) = p.kind => format!("local {}", self.place(name.span)),
                _ => return None,
            },
            _ => return None,
        })
    }
}

impl<'tcx> Visitor<'tcx> for Names<'tcx> {
    type NestedFilter = nested_filter::All;
    fn maybe_tcx(&mut self) -> TyCtxt<'tcx> {
        self.tcx
    }
    fn visit_path(&mut self, path: &Path<'tcx>, _: HirId) {
        if let Some(s) = path.segments.last()
            && !s.ident.span.in_derive_expansion()
            && let Some(r) = self.res(path.res)
        {
            let line = format!("{}\t{}\t{r}", self.place(s.ident.span), s.ident);
            self.out.insert(line);
        }
        intravisit::walk_path(self, path);
    }
}

struct Types<'tcx> {
    n: Names<'tcx>,
    results: Option<&'tcx TypeckResults<'tcx>>,
}

impl<'tcx> Types<'tcx> {
    fn args(&self, args: impl IntoIterator<Item = GenericArg<'tcx>>) -> Vec<String> {
        let one = |a: GenericArg<'tcx>| match a.kind() {
            GenericArgKind::Lifetime(_) => None,
            GenericArgKind::Type(t) => Some(self.ty(t)),
            GenericArgKind::Const(c) => Some(self.constant(c)),
        };
        args.into_iter().filter_map(one).collect()
    }
    fn constant(&self, c: ty::Const<'tcx>) -> String {
        match c.kind() {
            ty::ConstKind::Param(p) => p.name.to_string(),
            _ => c.try_to_value().and_then(|v| v.valtree.try_to_leaf()).map_or("_".into(), |v| v.to_bits_unchecked().to_string()),
        }
    }
    /// As `ftl-types` shows types.
    fn ty(&self, t: Ty<'tcx>) -> String {
        let name = |d| self.n.tcx.opt_item_name(d).map_or("?".to_string(), |n| n.to_string());
        match t.kind() {
            ty::Adt(d, args) => {
                let args = self.args(args);
                if args.is_empty() { name(d.did()) } else { format!("{}<{}>", name(d.did()), args.join(", ")) }
            }
            ty::Foreign(d) => name(d),
            ty::Array(t, n) => format!("[{}; {}]", self.ty(t), self.constant(n)),
            ty::Slice(t) => format!("[{}]", self.ty(t)),
            ty::RawPtr(t, m) => format!("*{} {}", m.ptr_str(), self.ty(t)),
            ty::Ref(_, t, m) => format!("&{}{}", m.prefix_str(), self.ty(t)),
            ty::FnDef(d, _) => format!("fn {}", name(d)),
            ty::FnPtr(s, _) => format!("fn({})", s.skip_binder().inputs_and_output.iter().map(|t| self.ty(t)).collect::<Vec<_>>().join(", ")),
            ty::Dynamic(p, _) => format!("dyn {}", p.principal_def_id().or(p.auto_traits().next()).map_or("?".into(), name)),
            ty::Closure(..) | ty::CoroutineClosure(..) => "closure".into(),
            ty::Coroutine(..) => "async".into(),
            ty::Tuple(l) => format!("({})", l.iter().map(|t| self.ty(t)).collect::<Vec<_>>().join(", ")),
            ty::Alias(_, a) => match a.kind {
                AliasTyKind::Projection { def_id } => format!("<{}>::{}", self.args(a.args)[0], name(def_id)),
                AliasTyKind::Opaque { .. } => "opaque".into(),
                _ => "?".into(),
            },
            ty::Param(p) if p.name.as_str().starts_with("impl ") => "impl".into(),
            _ => t.to_string(),
        }
    }
    fn write(&mut self, id: rustc_span::Ident, what: String) {
        if !id.span.in_derive_expansion() {
            self.n.out.insert(format!("{}\t{id}\t{what}", self.n.place(id.span)));
        }
    }
    fn path(&mut self, id: HirId, q: &QPath<'tcx>) {
        if let QPath::TypeRelative(_, s) = q
            && let Some(d) = self.results.and_then(|r| r.type_dependent_def_id(id))
        {
            self.write(s.ident, self.n.def(d));
        }
    }
}

impl<'tcx> Visitor<'tcx> for Types<'tcx> {
    type NestedFilter = nested_filter::All;
    fn maybe_tcx(&mut self) -> TyCtxt<'tcx> {
        self.n.tcx
    }
    fn visit_nested_body(&mut self, id: BodyId) {
        let old = self.results.replace(self.n.tcx.typeck_body(id));
        self.visit_body(self.n.tcx.hir_body(id));
        self.results = old;
    }
    fn visit_item(&mut self, i: &'tcx rustc_hir::Item<'tcx>) {
        let old = self.results.take();
        intravisit::walk_item(self, i);
        self.results = old;
    }
    fn visit_pat(&mut self, p: &'tcx Pat<'tcx>) {
        if let PatKind::Binding(_, _, name, _) = p.kind
            && let Some(t) = self.results.and_then(|r| r.node_type_opt(p.hir_id))
        {
            self.write(name, format!("local {}", self.ty(t)));
        }
        intravisit::walk_pat(self, p);
    }
    fn visit_expr(&mut self, e: &'tcx Expr<'tcx>) {
        match &e.kind {
            ExprKind::MethodCall(s, ..) => {
                if let Some(d) = self.results.and_then(|r| r.type_dependent_def_id(e.hir_id)) {
                    self.write(s.ident, self.n.def(d));
                }
            }
            ExprKind::Path(q) => self.path(e.hir_id, q),
            _ => {}
        }
        intravisit::walk_expr(self, e);
    }
}

struct Run;
impl rustc_driver::Callbacks for Run {
    fn after_expansion<'tcx>(&mut self, _: &rustc_interface::interface::Compiler, tcx: TyCtxt<'tcx>) -> rustc_driver::Compilation {
        let mut n = Names { tcx, out: BTreeSet::new() };
        if std::env::var_os("NAMES_TYPES").is_some() {
            // Constants among generic arguments get their type from what they are in.
            for d in tcx.hir_body_owners().filter(|&d| tcx.def_kind(d) != DefKind::AnonConst) {
                tcx.typeck(d);
            }
            let mut t = Types { n, results: None };
            tcx.hir_walk_toplevel_module(&mut t);
            n = t.n;
        } else {
            tcx.hir_walk_toplevel_module(&mut n);
        }
        let mut text = n.out.into_iter().collect::<Vec<_>>().join("\n");
        text.push('\n');
        std::fs::write(std::env::var_os("NAMES_OUT").expect("NAMES_OUT is not set"), text).unwrap();
        rustc_driver::Compilation::Stop
    }
}

fn main() -> std::process::ExitCode {
    let args: Vec<String> = std::env::args().collect();
    rustc_driver::catch_with_exit_code(|| rustc_driver::compiler_entrypoint(&args, &mut Run))
}
