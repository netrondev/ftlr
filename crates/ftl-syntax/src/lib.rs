//! Lexer and parser for Rust. The tree is a flat array of 16-byte nodes that point at tokens, so a
//! file is read with a handful of allocations.
//!
//! Macro calls and definitions keep their tokens; nothing is expanded here.

pub mod ast;
pub mod lex;
pub mod parse;

pub use ast::{As, Ast, Event, Kind, Node, What};
pub use lex::{Names, Tokens};
pub use parse::{Fragment, Fragments, parse, parse_file, parse_tokens};

#[derive(Debug, Clone, PartialEq)]
pub struct Error {
    /// Byte offset in the file.
    pub at: u32,
    pub what: &'static str,
}
