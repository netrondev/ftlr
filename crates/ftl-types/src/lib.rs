//! Type inference and trait selection.
//!
//! Lifetimes are ignored: they do not change what a program does. Programs are not checked for
//! errors; what does not fit here is a bug, since rustc accepted these crates.

mod auto;
mod binds;
pub mod check;
pub mod format;
pub mod infer;
pub mod items;
mod show;
pub mod tree;
pub mod ty;
pub mod value;
