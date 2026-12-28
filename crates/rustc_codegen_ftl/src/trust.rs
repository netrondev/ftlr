//! `-Cllvm-args=trust-deps`: compile dependencies without re-checking them.
//!
//! Cargo passes `--cap-lints allow` for crates that come from a registry or git, never for the
//! workspace's own crates. With this option such crates skip the queries whose only result is an
//! error message: borrow checking, unsafety, well-formedness, coherence, privacy and lints. Type
//! inference runs only for the functions that code or metadata is made from; for `cargo check` that
//! is few of them.
//!
//! This is a trade: a dependency that rustc would reject for one of those reasons is compiled
//! anyway. It is off by default.

use std::sync::OnceLock;

use rustc_hir::def::DefKind;
use rustc_hir::def_id::LocalDefId;
use rustc_index::bit_set::DenseBitSet;
use rustc_middle::ty::TyCtxt;
use rustc_middle::util::Providers;

static ORIGINAL: OnceLock<Providers> = OnceLock::new();

pub fn provide(providers: &mut Providers) {
    let original = ORIGINAL.get_or_init(|| *providers);
    let q = &mut providers.queries;
    q.mir_borrowck = |tcx, def| {
        // Opaque types take their hidden type from the borrow checker, with its regions.
        if tcx.typeck(def).hidden_types.is_empty() { Ok(tcx.arena.alloc(Default::default())) } else { (ORIGINAL.get().unwrap().queries.mir_borrowck)(tcx, def) }
    };
    let _ = original;
    // Everything that later stages need is computed when they ask for it; this query only forces the
    // rest, to find errors. What remains here is its bookkeeping.
    q.required_analysis = |tcx, ()| {
        tcx.ensure_done().hir_crate_items(());
        tcx.untracked().definitions.write().commit_end_of_determinism();
        tcx.ensure_ok().entry_fn(());
        tcx.ensure_ok().proc_macro_decls_static(());
        // These create definitions, which is not possible after the freeze.
        for owner in tcx.hir_crate_items(()).owners() {
            tcx.ensure_done().resolve_bound_vars(owner);
            if let DefKind::Trait | DefKind::Impl { .. } = tcx.def_kind(owner) {
                tcx.ensure_done().associated_item_def_ids(owner.def_id);
            }
        }
        tcx.par_hir_body_owners(|def| match tcx.def_kind(def) {
            DefKind::Static { .. } => tcx.ensure_ok().eval_static_initializer(def),
            DefKind::AnonConst => type_of_constant_argument(tcx, def),
            _ if tcx.needs_coroutine_by_move_body_def_id(def.to_def_id()) => {
                tcx.ensure_done().coroutine_by_move_body_def_id(def);
            }
            _ => {}
        });
        tcx.untracked().definitions.freeze();
    };
    q.check_liveness = |_, _| DenseBitSet::new_empty(0);
    q.check_unsafety = |_, _| ();
    q.check_match = |_, _| Ok(());
    q.check_transmutes = |_, _| Ok(());
    q.check_well_formed = |_, _| Ok(());
    q.coherent_trait = |_, _| Ok(());
    q.compare_impl_item = |_, _| Ok(());
    q.crate_inherent_impls_overlap_check = |_, _| Ok(());
    q.check_mod_attrs = |_, _| ();
    q.check_mod_unstable_api_usage = |_, _| ();
    q.check_mod_privacy = |_, _| ();
    q.check_mod_deathness = |_, _| ();
    q.check_private_in_public = |_, _| ();
    q.check_unused_traits = |_, _| ();
    q.lint_mod = |_, _| ();
}

/// The type of a constant argument is set while whatever contains it is checked; asking for it
/// earlier is an error.
fn type_of_constant_argument(tcx: TyCtxt<'_>, def: LocalDefId) {
    let hir = tcx.local_def_id_to_hir_id(def);
    let body = tcx.hir_parent_iter(hir).filter_map(|(_, n)| n.associated_body()).map(|b| b.0);
    match body.into_iter().find(|&d| tcx.def_kind(d) != DefKind::AnonConst) {
        Some(body) => drop(tcx.typeck(body)),
        None => {
            let item = tcx.hir_get_parent_item(hir).def_id;
            let _ = (ORIGINAL.get().unwrap().queries.check_well_formed)(tcx, item);
        }
    }
}
