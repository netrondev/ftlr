//! rustc codegen backend: MIR comes in through the `rustc_codegen_ssa` traits, becomes `ftl-ir`,
//! and leaves as ELF objects written by `ftl-x64`.
//!
//! What is not supported gives a warning when it is compiled and traps when it is reached; see
//! `CodegenCx::unsupported`.

#![feature(rustc_private)]

extern crate rustc_abi;
extern crate rustc_ast;
extern crate rustc_attr_ir;
extern crate rustc_codegen_ssa;
extern crate rustc_data_structures;
extern crate rustc_errors;
extern crate rustc_hir;
extern crate rustc_index;
extern crate rustc_lint_defs;
extern crate rustc_middle;
extern crate rustc_session;
extern crate rustc_span;
extern crate rustc_structures;
extern crate rustc_symbol_mangling;
extern crate rustc_target;
// Keeps a single copy of std and the compiler's statics in the process.
#[allow(unused_extern_crates)]
extern crate rustc_driver;

mod builder;
mod cx;
mod intrinsics;
mod trust;
mod types;
mod vector;
mod wide;

use std::any::Any;
use std::convert::Infallible;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use ftl_ir as ir;
use rustc_ast::expand::allocator::{AllocatorMethod, AllocatorTy, NO_ALLOC_SHIM_IS_UNSTABLE, default_fn_name, global_fn_name};
use rustc_codegen_ssa::back::lto::ThinModule;
use rustc_codegen_ssa::back::write::{CodegenContext, FatLtoInput, ModuleConfig, SharedEmitter, TargetMachineFactoryFn, ThinLtoInput};
use rustc_codegen_ssa::base::maybe_create_entry_wrapper;
use rustc_codegen_ssa::mono_item::MonoItemExt;
use rustc_codegen_ssa::traits::{CodegenBackend, ExtraBackendMethods, WriteBackendMethods};
use rustc_codegen_ssa::{CachedModuleCodegen, CompiledModule, CompiledModules, CrateInfo, ModuleCodegen, TargetConfig};
use rustc_data_structures::profiling::SelfProfilerRef;
use rustc_data_structures::unord::UnordSet;
use rustc_errors::DiagCtxt;
use rustc_middle::dep_graph::{IncrCompSession, hash_result};
use rustc_middle::ty::TyCtxt;
use rustc_session::config::{LtoCli, OptLevel};
use rustc_session::output::OutputType;
use rustc_session::{CodegenBackendInit, EarlySession, Session};
use rustc_span::{Symbol, sym};
use rustc_symbol_mangling::mangle_internal_symbol;
use rustc_target::spec::Arch;

use builder::Builder;
use cx::CodegenCx;

#[unsafe(no_mangle)]
pub fn __rustc_codegen_backend() -> Box<dyn CodegenBackend> {
    Box::new(FtlBackend { trusted: false })
}

struct FtlBackend {
    /// Compiling a dependency with `trust-deps`; see `trust`.
    trusted: bool,
}

impl CodegenBackend for FtlBackend {
    fn name(&self) -> &'static str {
        "ftl"
    }

    fn init(&mut self, sess: &EarlySession) -> (CodegenBackendInit, TargetConfig) {
        if sess.target.arch != Arch::X86_64 || sess.target.os != rustc_target::spec::Os::Linux {
            sess.dcx().fatal("the ftl backend supports only x86-64 Linux");
        }
        if !matches!(sess.early_lto(), LtoCli::Unspecified | LtoCli::No) {
            sess.dcx().fatal("the ftl backend does not support LTO");
        }
        self.trusted = sess.opts.cg.llvm_args.iter().any(|a| a == "trust-deps") && sess.opts.lint_cap == Some(rustc_lint_defs::Level::Allow);
        let init = CodegenBackendInit {
            backend_target_features: vec![],
            replaced_rustc_intrinsics: vec![],
            fallback_rustc_intrinsics: vec![],
            thin_lto_supported: false,
        };
        let features = [sym::fxsr, sym::sse, sym::sse2, Symbol::intern("x87")];
        let config = TargetConfig {
            rust_target_features: UnordSet::from_iter(features),
            has_reliable_f16: false,
            has_reliable_f16_math: false,
            has_reliable_f16b: false,
            has_reliable_f128: false,
            has_reliable_f128_math: false,
        };
        (init, config)
    }

    fn provide(&self, providers: &mut rustc_middle::util::Providers) {
        if self.trusted {
            trust::provide(providers);
        }
    }

    fn target_cpu(&self, sess: &Session) -> String {
        sess.opts.cg.target_cpu.clone().unwrap_or_else(|| sess.target.cpu.to_string())
    }

    fn codegen_crate(&self, tcx: TyCtxt<'_>) -> Box<dyn Any> {
        Box::new(rustc_codegen_ssa::base::codegen_crate(Driver, tcx))
    }

    fn join_codegen(&self, ongoing: Box<dyn Any>, sess: &Session, incr: Option<&mut IncrCompSession>) -> Box<dyn Any> {
        ongoing.downcast::<rustc_codegen_ssa::back::write::OngoingCodegen<Driver>>().unwrap().join(sess, incr)
    }

    fn perform_lto(&self, pending: Box<dyn Any>, sess: &Session, incr: Option<&mut IncrCompSession>, crate_info: &CrateInfo) -> CompiledModules {
        pending.downcast::<rustc_codegen_ssa::back::write::PendingLto<Driver>>().unwrap().perform_lto(sess, incr, crate_info)
    }
}

#[derive(Copy, Clone)]
struct Driver;

fn codegen_unit(tcx: TyCtxt<'_>, name: Symbol) -> ModuleCodegen<ir::Module> {
    let cgu = tcx.codegen_unit(name);
    let mut cx = CodegenCx::new(tcx, cgu);
    let items = cgu.items_in_deterministic_order(tcx);
    for &(item, data) in &items {
        item.predefine::<Builder<'_, '_>>(&mut cx, name.as_str(), data.linkage, data.visibility);
    }
    for &(item, data) in &items {
        item.define::<Builder<'_, '_>>(&mut cx, name.as_str(), data);
    }
    maybe_create_entry_wrapper::<Builder<'_, '_>>(&cx, cgu);
    ModuleCodegen::new_regular(name.to_string(), cx.finish())
}

impl ExtraBackendMethods for Driver {
    type Module = ir::Module;

    fn codegen_allocator<'tcx>(&self, tcx: TyCtxt<'tcx>, _: &str, methods: &[AllocatorMethod]) -> ir::Module {
        let mut m = ir::Module::default();
        for method in methods {
            let words: usize = method
                .inputs
                .iter()
                .map(|i| match i.ty {
                    AllocatorTy::Layout => 2,
                    AllocatorTy::Ptr | AllocatorTy::Usize => 1,
                    _ => panic!("invalid allocator argument"),
                })
                .sum();
            let rets = match method.output {
                AllocatorTy::ResultPtr => vec![ir::Ty::PTR],
                _ => vec![],
            };
            let sig = ir::Sig { params: vec![ir::Param::Val(ir::Ty::I64); words], rets };
            let to = m.declare(mangle_internal_symbol(tcx, &default_fn_name(method.name)), ir::Linkage::Import);
            let from = m.declare(mangle_internal_symbol(tcx, &global_fn_name(method.name)), ir::Linkage::Export);
            let mut f = ir::Function::new(sig.clone());
            let block = f.new_block();
            let mut b = ir::Builder::new(&mut f, block);
            let args: Vec<_> = (0..words as u32).map(|k| b.param(k)).collect();
            let has_ret = !sig.rets.is_empty();
            let r = b.call(ir::Callee::Sym(to), sig, &args);
            b.ret(if has_ret { std::slice::from_ref(&r) } else { &[] });
            m.define(from, ir::Def::Func(Box::new(f)));
        }
        let mut f = ir::Function::new(ir::Sig::default());
        let block = f.new_block();
        ir::Builder::new(&mut f, block).ret(&[]);
        let s = m.declare(mangle_internal_symbol(tcx, NO_ALLOC_SHIM_IS_UNSTABLE), ir::Linkage::Export);
        m.define(s, ir::Def::Func(Box::new(f)));
        m
    }

    fn compile_codegen_unit(&self, tcx: TyCtxt<'_>, name: Symbol, _: bool) -> (ModuleCodegen<ir::Module>, u64) {
        let start = Instant::now();
        let _timer = tcx.prof.generic_activity_with_arg("ftl_build_ir", name.as_str());
        let dep_node = tcx.codegen_unit(name).codegen_dep_node(tcx);
        let (module, _) = tcx.dep_graph.with_task(dep_node, tcx, || codegen_unit(tcx, name), Some(hash_result));
        (module, start.elapsed().as_nanos() as u64)
    }
}

impl WriteBackendMethods for Driver {
    type Module = ir::Module;
    type ModuleBuffer = Infallible2;
    type TargetMachine = ();
    type ThinData = Infallible;

    fn target_machine_factory(&self, _: &Session) -> TargetMachineFactoryFn<Self> {
        Arc::new(|_, _| ())
    }
    fn optimize_and_codegen_fat_lto(
        _: &Session,
        _: &CodegenContext,
        _: &SharedEmitter,
        _: TargetMachineFactoryFn<Self>,
        _: &[String],
        _: &[PathBuf],
        _: Vec<FatLtoInput<Self>>,
    ) -> CompiledModule {
        unreachable!()
    }
    fn run_thin_lto(
        _: &Session,
        _: &CodegenContext,
        _: Option<&IncrCompSession>,
        _: &[String],
        _: &[PathBuf],
        _: Vec<ThinLtoInput<Self>>,
    ) -> (Vec<ThinModule<Self>>, Vec<CachedModuleCodegen>) {
        unreachable!()
    }
    fn optimize(_: &CodegenContext, prof: &SelfProfilerRef, _: &SharedEmitter, module: &mut ModuleCodegen<ir::Module>, config: &ModuleConfig) {
        let _timer = prof.generic_activity_with_arg("ftl_optimize", &*module.name);
        let level = match config.opt_level {
            None | Some(OptLevel::No) => ftl_opt::Level::Quick,
            _ => ftl_opt::Level::Full,
        };
        ftl_opt::optimize(&mut module.module_llvm, level);
    }
    fn optimize_and_codegen_thin(
        _: &CodegenContext,
        _: &SelfProfilerRef,
        _: &SharedEmitter,
        _: TargetMachineFactoryFn<Self>,
        _: ThinModule<Self>,
    ) -> CompiledModule {
        unreachable!()
    }

    fn codegen(cgcx: &CodegenContext, prof: &SelfProfilerRef, emitter: &SharedEmitter, module: ModuleCodegen<ir::Module>, _: &ModuleConfig) -> CompiledModule {
        let _timer = prof.generic_activity_with_arg("ftl_codegen", &*module.name);
        let path = cgcx.output_filenames.temp_path_for_cgu(OutputType::Object, &module.name);
        let written = ftl_x64::write_object(&module.module_llvm).and_then(|bytes| std::fs::write(&path, bytes).map_err(|e| e.to_string()));
        if let Err(e) = written {
            let dcx = DiagCtxt::new(Box::new(emitter.clone()));
            dcx.handle().fatal(format!("cannot write {}: {e}", path.display()));
        }
        CompiledModule {
            name: module.name,
            kind: module.kind,
            object: Some(path),
            global_asm_object: None,
            dwarf_object: None,
            bytecode: None,
            assembly: None,
            llvm_ir: None,
        }
    }

    fn serialize_module(_: ir::Module, _: bool) -> Infallible2 {
        unreachable!()
    }
}

/// LTO is refused in `init`, so no module is ever serialized.
pub enum Infallible2 {}
impl rustc_codegen_ssa::traits::ModuleBufferMethods for Infallible2 {
    fn data(&self) -> &[u8] {
        match *self {}
    }
}
