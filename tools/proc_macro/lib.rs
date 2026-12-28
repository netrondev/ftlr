//! What procedural macros see as `proc_macro` when `ftlr` compiles them: a program that reads tokens
//! as text, and writes tokens as text. It has no connection to a compiler besides `serve`.
//!
//! A span is the number of an identifier or literal in the input, counted from 1, or 0 for the place
//! of the call. The compiler finds the scope of an identifier with it.
#![allow(clippy::all)]

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::{CStr, CString};
use std::fmt::{self, Write as _};
use std::io::{BufRead, Read, Write};
use std::ops::{Bound, Range, RangeBounds};
use std::path::PathBuf;
use std::rc::Rc;
use std::str::FromStr;

#[path = "spaces.rs"]
mod spaces;
use spaces::{Piece, What};

/// What stands for the brackets of a group without delimiters, and for `$crate`, between processes.
const OPEN: &str = "__ftl_open";
const CLOSE: &str = "__ftl_close";

pub fn is_available() -> bool {
    true
}

// Spans.

#[derive(Clone, Copy)]
pub struct Span(u32);

impl Span {
    pub fn call_site() -> Span {
        Span(0)
    }
    pub fn mixed_site() -> Span {
        Span(0)
    }
    pub fn def_site() -> Span {
        Span(0)
    }
    pub fn resolved_at(&self, other: Span) -> Span {
        other
    }
    pub fn located_at(&self, _: Span) -> Span {
        *self
    }
    pub fn parent(&self) -> Option<Span> {
        None
    }
    pub fn source(&self) -> Span {
        *self
    }
    pub fn start(&self) -> Span {
        *self
    }
    pub fn end(&self) -> Span {
        *self
    }
    pub fn line(&self) -> usize {
        1
    }
    pub fn column(&self) -> usize {
        1
    }
    pub fn byte_range(&self) -> Range<usize> {
        self.0 as usize..self.0 as usize
    }
    pub fn file(&self) -> String {
        String::new()
    }
    pub fn local_file(&self) -> Option<PathBuf> {
        None
    }
    pub fn join(&self, _: Span) -> Option<Span> {
        Some(*self)
    }
    pub fn eq(&self, other: &Span) -> bool {
        self.0 == other.0
    }
    pub fn source_text(&self) -> Option<String> {
        None
    }
}
impl fmt::Debug for Span {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "#0 bytes({0}..{0})", self.0)
    }
}

// Trees.

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Delimiter {
    Parenthesis,
    Brace,
    Bracket,
    None,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Spacing {
    Joint,
    Alone,
}

#[derive(Clone)]
pub enum TokenTree {
    Group(Group),
    Ident(Ident),
    Punct(Punct),
    Literal(Literal),
}
impl TokenTree {
    fn set_near(&mut self, near: bool) {
        match self {
            TokenTree::Group(t) => t.near = [near; 2],
            TokenTree::Ident(t) => t.near = near,
            TokenTree::Punct(t) => t.near = near,
            TokenTree::Literal(t) => t.near = near,
        }
    }
    pub fn span(&self) -> Span {
        match self {
            TokenTree::Group(t) => t.span(),
            TokenTree::Ident(t) => t.span(),
            TokenTree::Punct(t) => t.span(),
            TokenTree::Literal(t) => t.span(),
        }
    }
    pub fn set_span(&mut self, span: Span) {
        match self {
            TokenTree::Group(t) => t.set_span(span),
            TokenTree::Ident(t) => t.set_span(span),
            TokenTree::Punct(t) => t.set_span(span),
            TokenTree::Literal(t) => t.set_span(span),
        }
    }
}
impl fmt::Debug for TokenTree {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TokenTree::Group(t) => t.fmt(f),
            TokenTree::Ident(t) => t.fmt(f),
            TokenTree::Punct(t) => t.fmt(f),
            TokenTree::Literal(t) => t.fmt(f),
        }
    }
}
impl fmt::Display for TokenTree {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TokenTree::Group(t) => t.fmt(f),
            TokenTree::Ident(t) => t.fmt(f),
            TokenTree::Punct(t) => t.fmt(f),
            TokenTree::Literal(t) => t.fmt(f),
        }
    }
}
impl From<Group> for TokenTree {
    fn from(t: Group) -> Self {
        TokenTree::Group(t)
    }
}
impl From<Ident> for TokenTree {
    fn from(t: Ident) -> Self {
        TokenTree::Ident(t)
    }
}
impl From<Punct> for TokenTree {
    fn from(t: Punct) -> Self {
        TokenTree::Punct(t)
    }
}
impl From<Literal> for TokenTree {
    fn from(t: Literal) -> Self {
        TokenTree::Literal(t)
    }
}

#[derive(Clone)]
pub struct Group {
    delimiter: Delimiter,
    stream: TokenStream,
    span: Span,
    /// Whether something follows its two delimiters without a space.
    near: [bool; 2],
}
impl Group {
    pub fn new(delimiter: Delimiter, stream: TokenStream) -> Group {
        Group { delimiter, stream, span: Span(0), near: [false; 2] }
    }
    pub fn delimiter(&self) -> Delimiter {
        self.delimiter
    }
    pub fn stream(&self) -> TokenStream {
        self.stream.clone()
    }
    pub fn span(&self) -> Span {
        self.span
    }
    pub fn span_open(&self) -> Span {
        self.span
    }
    pub fn span_close(&self) -> Span {
        self.span
    }
    pub fn set_span(&mut self, span: Span) {
        self.span = span;
    }
}
impl fmt::Display for Group {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut all = vec![];
        pieces(std::slice::from_ref(&TokenTree::Group(self.clone())), &mut all);
        f.write_str(&spaces::text(&all))
    }
}
impl fmt::Debug for Group {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Group").field("delimiter", &self.delimiter).field("stream", &self.stream).field("span", &self.span).finish()
    }
}

#[derive(Clone)]
pub struct Punct {
    ch: char,
    spacing: Spacing,
    span: Span,
    near: bool,
}
impl Punct {
    pub fn new(ch: char, spacing: Spacing) -> Punct {
        if !"=<>!~+-*/%^&|@.,;:#$?'".contains(ch) {
            panic!("unsupported character `{:?}`", ch);
        }
        Punct { ch, spacing, span: Span(0), near: false }
    }
    pub fn as_char(&self) -> char {
        self.ch
    }
    pub fn spacing(&self) -> Spacing {
        self.spacing
    }
    pub fn span(&self) -> Span {
        self.span
    }
    pub fn set_span(&mut self, span: Span) {
        self.span = span;
    }
}
impl fmt::Display for Punct {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_char(self.ch)
    }
}
impl fmt::Debug for Punct {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Punct").field("ch", &self.ch).field("spacing", &self.spacing).field("span", &self.span).finish()
    }
}
impl PartialEq<char> for Punct {
    fn eq(&self, c: &char) -> bool {
        self.ch == *c
    }
}
impl PartialEq<Punct> for char {
    fn eq(&self, p: &Punct) -> bool {
        *self == p.ch
    }
}

#[derive(Clone)]
pub struct Ident {
    /// With `r#` if it has that.
    name: Rc<str>,
    span: Span,
    near: bool,
}
fn is_start(c: char) -> bool {
    c == '_' || c.is_alphabetic()
}
fn is_name(c: char) -> bool {
    c == '_' || c.is_alphanumeric()
}
impl Ident {
    pub fn new(name: &str, span: Span) -> Ident {
        let plain = name.strip_prefix("r#").unwrap_or(name);
        let plain = plain.strip_prefix('$').unwrap_or(plain);
        if !(plain.starts_with(is_start) && plain.chars().all(is_name)) {
            panic!("`{:?}` is not a valid identifier", name);
        }
        Ident { name: name.into(), span, near: false }
    }
    pub fn new_raw(name: &str, span: Span) -> Ident {
        Ident::new(&format!("r#{name}"), span)
    }
    pub fn span(&self) -> Span {
        self.span
    }
    pub fn set_span(&mut self, span: Span) {
        self.span = span;
    }
}
impl fmt::Display for Ident {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.name)
    }
}
impl fmt::Debug for Ident {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Ident").field("ident", &self.to_string()).field("span", &self.span).finish()
    }
}

#[derive(Clone)]
pub struct Literal {
    text: Rc<str>,
    span: Span,
    near: bool,
}
macro_rules! numbers {
    ($($suffixed:ident $unsuffixed:ident $t:ident)*) => {$(
        pub fn $suffixed(n: $t) -> Literal {
            Literal::of(format!("{n}{}", stringify!($t)))
        }
        pub fn $unsuffixed(n: $t) -> Literal {
            Literal::of(n.to_string())
        }
    )*};
}
macro_rules! floats {
    ($($suffixed:ident $unsuffixed:ident $t:ident)*) => {$(
        pub fn $suffixed(n: $t) -> Literal {
            assert!(n.is_finite(), "Invalid float literal {n}");
            Literal::of(format!("{n}{}", stringify!($t)))
        }
        pub fn $unsuffixed(n: $t) -> Literal {
            assert!(n.is_finite(), "Invalid float literal {n}");
            let mut s = n.to_string();
            if !s.contains('.') {
                s.push_str(".0");
            }
            Literal::of(s)
        }
    )*};
}
fn bytes_text(b: &[u8]) -> String {
    let mut s = String::new();
    for &b in b {
        match b {
            b'\0' => s.push_str("\\0"),
            b'"' => s.push_str("\\\""),
            b'\'' => s.push('\''),
            _ => s.extend(std::ascii::escape_default(b).map(char::from)),
        }
    }
    s
}
/// The bytes that the text between the quotes of a literal stands for.
fn unescape(s: &str) -> Option<Vec<u8>> {
    let mut out = vec![];
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.extend(c.encode_utf8(&mut [0; 4]).bytes());
            continue;
        }
        match it.next()? {
            'n' => out.push(b'\n'),
            'r' => out.push(b'\r'),
            't' => out.push(b'\t'),
            '0' => out.push(0),
            '\\' => out.push(b'\\'),
            '\'' => out.push(b'\''),
            '"' => out.push(b'"'),
            'x' => out.push(((it.next()?.to_digit(16)? << 4) | it.next()?.to_digit(16)?) as u8),
            'u' => {
                let mut n = 0;
                it.next()?;
                loop {
                    match it.next()? {
                        '}' => break,
                        '_' => {}
                        c => n = n * 16 + c.to_digit(16)?,
                    }
                }
                out.extend(char::from_u32(n)?.encode_utf8(&mut [0; 4]).bytes());
            }
            '\n' => {
                while it.peek().is_some_and(|c| c.is_ascii_whitespace()) {
                    it.next();
                }
            }
            _ => return None,
        }
    }
    Some(out)
}
#[derive(Debug, PartialEq, Eq)]
pub enum ConversionErrorKind {
    FailedToUnescape,
    InvalidLiteralKind,
}
impl Literal {
    fn of(text: impl Into<Rc<str>>) -> Literal {
        Literal { text: text.into(), span: Span(0), near: false }
    }
    numbers! {
        u8_suffixed u8_unsuffixed u8
        u16_suffixed u16_unsuffixed u16
        u32_suffixed u32_unsuffixed u32
        u64_suffixed u64_unsuffixed u64
        u128_suffixed u128_unsuffixed u128
        usize_suffixed usize_unsuffixed usize
        i8_suffixed i8_unsuffixed i8
        i16_suffixed i16_unsuffixed i16
        i32_suffixed i32_unsuffixed i32
        i64_suffixed i64_unsuffixed i64
        i128_suffixed i128_unsuffixed i128
        isize_suffixed isize_unsuffixed isize
    }
    floats! {
        f32_suffixed f32_unsuffixed f32
        f64_suffixed f64_unsuffixed f64
    }
    pub fn string(s: &str) -> Literal {
        let mut text = String::from("\"");
        for c in s.chars() {
            if c == '\'' { text.push(c) } else { text.extend(c.escape_debug()) }
        }
        text.push('"');
        Literal::of(text)
    }
    pub fn character(c: char) -> Literal {
        if c == '"' {
            return Literal::of("'\"'");
        }
        Literal::of(format!("'{}'", c.escape_debug()))
    }
    pub fn byte_character(b: u8) -> Literal {
        Literal::of(match b {
            b'\'' => "b'\\''".to_string(),
            b'"' => "b'\"'".to_string(),
            _ => format!("b'{}'", bytes_text(&[b])),
        })
    }
    pub fn byte_string(b: &[u8]) -> Literal {
        Literal::of(format!("b\"{}\"", bytes_text(b)))
    }
    pub fn c_string(s: &CStr) -> Literal {
        Literal::of(format!("c\"{}\"", bytes_text(s.to_bytes())))
    }
    pub fn span(&self) -> Span {
        self.span
    }
    pub fn set_span(&mut self, span: Span) {
        self.span = span;
    }
    pub fn subspan<R: RangeBounds<usize>>(&self, range: R) -> Option<Span> {
        let n = self.text.len();
        let from = match range.start_bound() {
            Bound::Included(&k) => k,
            Bound::Excluded(&k) => k + 1,
            Bound::Unbounded => 0,
        };
        let to = match range.end_bound() {
            Bound::Included(&k) => k + 1,
            Bound::Excluded(&k) => k,
            Bound::Unbounded => n,
        };
        (from <= to && to <= n).then_some(self.span)
    }
    fn inner(&self, prefix: &str, quote: char) -> Result<Vec<u8>, ConversionErrorKind> {
        let s = self.text.strip_prefix(prefix).ok_or(ConversionErrorKind::InvalidLiteralKind)?;
        if let Some(raw) = s.strip_prefix('r')
            && quote == '"'
        {
            let raw = raw.trim_matches('#');
            return Ok(raw[1..raw.len() - 1].as_bytes().to_vec());
        }
        if !s.starts_with(quote) {
            return Err(ConversionErrorKind::InvalidLiteralKind);
        }
        unescape(&s[1..s.rfind(quote).unwrap()]).ok_or(ConversionErrorKind::FailedToUnescape)
    }
    pub fn str_value(&self) -> Result<String, ConversionErrorKind> {
        String::from_utf8(self.inner("", '"')?).map_err(|_| ConversionErrorKind::FailedToUnescape)
    }
    pub fn byte_str_value(&self) -> Result<Vec<u8>, ConversionErrorKind> {
        self.inner("b", '"')
    }
    pub fn cstr_value(&self) -> Result<CString, ConversionErrorKind> {
        CString::new(self.inner("c", '"')?).map_err(|_| ConversionErrorKind::FailedToUnescape)
    }
}
impl FromStr for Literal {
    type Err = LexError;
    fn from_str(s: &str) -> Result<Self, LexError> {
        let minus = s.starts_with('-');
        let t = lex(&s[minus as usize..], None)?;
        match &t.0[..] {
            [TokenTree::Literal(l)] if l.text.len() + minus as usize == s.len() => Ok(Literal::of(s)),
            _ => Err(LexError("not a literal".into())),
        }
    }
}
impl fmt::Display for Literal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text)
    }
}
impl fmt::Debug for Literal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Literal").field("text", &self.text).field("span", &self.span).finish()
    }
}

// Streams.

#[derive(Clone, Default)]
pub struct TokenStream(Rc<Vec<TokenTree>>);

impl TokenStream {
    pub fn new() -> TokenStream {
        TokenStream::default()
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}
impl From<TokenTree> for TokenStream {
    fn from(t: TokenTree) -> Self {
        TokenStream(Rc::new(vec![t]))
    }
}
impl FromIterator<TokenTree> for TokenStream {
    fn from_iter<I: IntoIterator<Item = TokenTree>>(it: I) -> Self {
        TokenStream(Rc::new(it.into_iter().collect()))
    }
}
impl FromIterator<TokenStream> for TokenStream {
    fn from_iter<I: IntoIterator<Item = TokenStream>>(it: I) -> Self {
        let mut s = TokenStream::new();
        s.extend(it);
        s
    }
}
impl Extend<TokenTree> for TokenStream {
    fn extend<I: IntoIterator<Item = TokenTree>>(&mut self, it: I) {
        Rc::make_mut(&mut self.0).extend(it);
    }
}
impl Extend<TokenStream> for TokenStream {
    fn extend<I: IntoIterator<Item = TokenStream>>(&mut self, it: I) {
        for s in it {
            if self.0.is_empty() {
                *self = s;
            } else if !s.0.is_empty() {
                Rc::make_mut(&mut self.0).extend(s);
            }
        }
    }
}
impl fmt::Display for TokenStream {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut all = vec![];
        pieces(&self.0, &mut all);
        f.write_str(&spaces::text(&all))
    }
}
impl fmt::Debug for TokenStream {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("TokenStream ")?;
        f.debug_list().entries(self.0.iter()).finish()
    }
}
impl FromStr for TokenStream {
    type Err = LexError;
    fn from_str(s: &str) -> Result<Self, LexError> {
        lex(s, None)
    }
}
impl IntoIterator for TokenStream {
    type Item = TokenTree;
    type IntoIter = token_stream::IntoIter;
    fn into_iter(self) -> token_stream::IntoIter {
        token_stream::IntoIter { all: self.0, at: 0 }
    }
}
pub mod token_stream {
    pub use super::TokenStream;
    use super::{Rc, TokenTree};

    #[derive(Clone)]
    pub struct IntoIter {
        pub(super) all: Rc<Vec<TokenTree>>,
        pub(super) at: usize,
    }
    impl Iterator for IntoIter {
        type Item = TokenTree;
        fn next(&mut self) -> Option<TokenTree> {
            let mut t = self.all.get(self.at).cloned();
            self.at += 1;
            // Whoever puts it elsewhere does not want what was around it here.
            if let Some(t) = &mut t {
                t.set_near(false);
            }
            t
        }
        fn size_hint(&self) -> (usize, Option<usize>) {
            let n = self.all.len().saturating_sub(self.at);
            (n, Some(n))
        }
    }
}

/// What is written of tokens, for people and for macros that look at text.
fn pieces(all: &[TokenTree], out: &mut Vec<Piece>) {
    let mut k = 0;
    while let Some(t) = all.get(k) {
        k += 1;
        let (text, what, near) = match t {
            TokenTree::Group(g) => {
                let (open, close) = match g.delimiter {
                    Delimiter::Parenthesis => ("(", ")"),
                    Delimiter::Brace => ("{", "}"),
                    Delimiter::Bracket => ("[", "]"),
                    Delimiter::None => ("", ""),
                };
                let of = |s: &str| s.bytes().next().unwrap_or(0);
                out.push(Piece { text: open.into(), what: What::Open(of(open)), alone: !g.near[0] });
                pieces(&g.stream.0, out);
                (close.to_string(), What::Close(of(close)), g.near[1])
            }
            TokenTree::Ident(i) if i.name.starts_with("$crate") => ("$crate".to_string(), What::Word(true), i.near),
            TokenTree::Ident(i) => (i.name.to_string(), What::Word(spaces::WORDS.contains(&&*i.name)), i.near),
            TokenTree::Literal(l) => (l.text.to_string(), What::Other, l.near),
            TokenTree::Punct(p) if p.ch == '\'' && let Some(TokenTree::Ident(i)) = all.get(k) => {
                k += 1;
                (format!("'{}", i.name), What::Other, i.near)
            }
            TokenTree::Punct(p) => {
                // `=` and `>` that belong together are one sign.
                let sign = |k: usize| if let Some(TokenTree::Punct(p)) = all.get(k) { Some((p.ch, p.spacing == Spacing::Joint, p.near)) } else { None };
                let is = |s: &&&str| s.chars().enumerate().all(|(j, c)| sign(k - 1 + j).is_some_and(|p| p.0 == c && (p.1 || j + 1 == s.len())));
                let text = spaces::SIGNS.iter().find(is).map_or_else(|| p.ch.to_string(), |s| s.to_string());
                k += text.len() - 1;
                let last = sign(k - 1).unwrap();
                (text, What::Sign, last.1 || last.2)
            }
        };
        out.push(Piece { text, what, alone: !near });
    }
}

/// Writes tokens for the compiler.
#[derive(Default)]
struct Printer {
    text: String,
    spans: Vec<u32>,
    joint: bool,
}
impl Printer {
    fn word(&mut self, s: &str) {
        if !self.text.is_empty() && !self.joint {
            self.text.push(' ');
        }
        self.joint = false;
        self.text.push_str(s);
    }
    fn mark(&mut self, s: &str, span: Span) {
        self.word(s);
        self.spans.push(span.0);
    }
    fn stream(&mut self, s: &TokenStream) {
        s.0.iter().for_each(|t| self.tree(t));
    }
    fn tree(&mut self, t: &TokenTree) {
        match t {
            TokenTree::Group(g) => {
                let (open, close) = match g.delimiter {
                    Delimiter::Parenthesis => ("(", ")"),
                    Delimiter::Brace => ("{", "}"),
                    Delimiter::Bracket => ("[", "]"),
                    // With marks around it.
                    Delimiter::None => {
                        self.mark(OPEN, g.span);
                        self.stream(&g.stream);
                        self.joint = false;
                        return self.mark(CLOSE, g.span);
                    }
                };
                self.word(open);
                if g.delimiter == Delimiter::Brace {
                    self.spans.push(g.span.0);
                }
                self.stream(&g.stream);
                self.joint = false;
                self.word(close);
            }
            TokenTree::Ident(i) => {
                match i.name.strip_prefix("$crate") {
                    Some(k) => self.word(&format!("__ftl_crate{k}")),
                    _ => self.word(&i.name),
                }
                self.spans.push(i.span.0);
            }
            TokenTree::Punct(p) => {
                self.word(p.ch.encode_utf8(&mut [0; 4]));
                self.joint = p.spacing == Spacing::Joint || p.ch == '\'';
                if p.ch == '|' {
                    self.spans.push(p.span.0);
                }
            }
            TokenTree::Literal(l) => {
                self.word(&l.text);
                self.spans.push(l.span.0);
            }
        }
    }
}

// Text to tokens.

#[derive(Debug)]
pub struct LexError(String);
impl fmt::Display for LexError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for LexError {}

struct Opened {
    delimiter: Delimiter,
    span: Span,
    near: bool,
    out: Vec<TokenTree>,
}

/// With `numbers`, which has the last one given, identifiers, literals, `{` and `|` get numbers as
/// spans, as the compiler counts them.
fn lex(text: &str, numbers: Option<&mut u32>) -> Result<TokenStream, LexError> {
    let counted = numbers.is_some();
    let mut none = 0;
    let n = numbers.unwrap_or(&mut none);
    let b = text.as_bytes();
    let fail = |s: &str| Err(LexError(s.to_string()));
    let mut levels = vec![Opened { delimiter: Delimiter::None, span: Span(0), near: false, out: vec![] }];
    let mut span = || {
        *n += 1;
        Span(if counted { *n } else { 0 })
    };
    let mut p = 0;
    let at = |k: usize| b.get(k).copied().unwrap_or(0);
    // Whether another token follows right there.
    let near = |k: usize| !(matches!(at(k), 0 | b')' | b']' | b'}') || at(k).is_ascii_whitespace() || at(k) == b'/' && matches!(at(k + 1), b'/' | b'*'));
    let first = |k: usize| text.get(k..).and_then(|s| s.chars().next()).unwrap_or('\0');
    let name_end = |mut k: usize| {
        while is_name(first(k)) {
            k += first(k).len_utf8();
        }
        k
    };
    while p < b.len() {
        let c = b[p];
        let start = p;
        if c.is_ascii_whitespace() {
            p += 1;
            continue;
        }
        if c == b'/' && (at(p + 1) == b'/' || at(p + 1) == b'*') {
            let line = at(p + 1) == b'/';
            if line {
                while p < b.len() && b[p] != b'\n' {
                    p += 1;
                }
            } else {
                let mut depth = 0;
                loop {
                    match (at(p), at(p + 1)) {
                        (b'/', b'*') => (depth += 1, p += 2).1,
                        (b'*', b'/') => (depth -= 1, p += 2).1,
                        _ => p += 1,
                    }
                    if depth == 0 {
                        break;
                    }
                    if p >= b.len() {
                        return fail("a comment without an end");
                    }
                }
            }
            let s = &text[start..p];
            let inner = s.starts_with("//!") || s.starts_with("/*!");
            let outer = s.starts_with("///") && !s.starts_with("////") || s.starts_with("/**") && !s.starts_with("/***") && s.len() > 4;
            if inner || outer {
                let s = if line { &s[3..] } else { &s[3..s.len() - 2] };
                let out = &mut levels.last_mut().unwrap().out;
                out.push(Punct::new('#', Spacing::Alone).into());
                if inner {
                    out.push(Punct::new('!', Spacing::Alone).into());
                }
                let doc: [TokenTree; 3] = [Ident::new("doc", Span(0)).into(), Punct::new('=', Spacing::Alone).into(), Literal::string(s).into()];
                out.push(Group::new(Delimiter::Bracket, doc.into_iter().collect()).into());
            }
            continue;
        }
        if let b'(' | b'[' | b'{' = c {
            let delimiter = match c {
                b'(' => Delimiter::Parenthesis,
                b'[' => Delimiter::Bracket,
                _ => Delimiter::Brace,
            };
            let span = if c == b'{' { span() } else { Span(0) };
            p += 1;
            levels.push(Opened { delimiter, span, near: near(p), out: vec![] });
            continue;
        }
        if let b')' | b']' | b'}' = c {
            let l = levels.pop().unwrap();
            let same = matches!((c, l.delimiter), (b')', Delimiter::Parenthesis) | (b']', Delimiter::Bracket) | (b'}', Delimiter::Brace));
            if !same || levels.is_empty() {
                return fail("unexpected closing delimiter");
            }
            let mut g = Group::new(l.delimiter, TokenStream(Rc::new(l.out)));
            g.set_span(l.span);
            p += 1;
            g.near = [l.near, near(p)];
            levels.last_mut().unwrap().out.push(g.into());
            continue;
        }
        // Strings and characters, after an optional prefix.
        let mut q = p;
        while q < p + 2 && matches!(at(q), b'b' | b'c' | b'r') {
            q += 1;
        }
        let raw = q > p && at(q - 1) == b'r';
        let mut hashes = 0;
        while raw && at(q + hashes) == b'#' {
            hashes += 1;
        }
        let prefix = matches!(&b[p..q], b"" | b"b" | b"c" | b"r" | b"br" | b"cr");
        let mut end = None;
        if prefix && at(q + hashes) == b'"' {
            let mut k = q + hashes + 1;
            loop {
                match at(k) {
                    0 if k >= b.len() => return fail("a string without an end"),
                    b'\\' if !raw => k += 2,
                    b'"' if (1..=hashes).all(|h| at(k + h) == b'#') => break,
                    _ => k += 1,
                }
            }
            end = Some(k + 1 + hashes);
        } else if at(q) == b'\'' && (q == p || &b[p..q] == b"b") {
            if at(q + 1) == b'\\' {
                let mut k = q + 3;
                while k < b.len() && b[k] != b'\'' {
                    k += 1;
                }
                end = Some(k + 1);
            } else if at(q + 1 + first(q + 1).len_utf8()) == b'\'' {
                end = Some(q + 2 + first(q + 1).len_utf8());
            }
        } else if c.is_ascii_digit() {
            let mut k = p;
            let hex = c == b'0' && matches!(at(p + 1), b'x' | b'b' | b'o');
            loop {
                k = name_end(k);
                // `1e-4`
                if !hex && matches!(at(k), b'+' | b'-') && matches!(at(k - 1), b'e' | b'E') && at(k + 1).is_ascii_digit() {
                    k += 1;
                } else if !hex && at(k) == b'.' && !text[p..k].contains('.') && at(k + 1) != b'.' && !is_start(first(k + 1)) {
                    k += 1;
                } else {
                    break;
                }
            }
            end = Some(k);
        }
        let out = &mut levels.last_mut().unwrap().out;
        if let Some(e) = end {
            // A suffix.
            p = if is_start(first(e)) && !c.is_ascii_digit() { name_end(e) } else { e };
            out.push(Literal { text: text[start..p].into(), span: span(), near: near(p) }.into());
            continue;
        }
        let ch = first(p);
        if is_start(ch) {
            if text[p..].starts_with("r#") && is_start(first(p + 2)) {
                p += 2;
            }
            p = name_end(p);
            let name = &text[start..p];
            let span = span();
            if counted && name == OPEN {
                levels.push(Opened { delimiter: Delimiter::None, span, near: false, out: vec![] });
            } else if counted && name == CLOSE {
                let l = levels.pop().unwrap();
                let mut group = Group::new(Delimiter::None, TokenStream(Rc::new(l.out)));
                group.set_span(l.span);
                levels.last_mut().unwrap().out.push(group.into());
            } else if let (true, Some(k)) = (counted, name.strip_prefix("__ftl_crate")) {
                out.push(Ident { name: format!("$crate{k}").into(), span, near: near(p) }.into());
            } else {
                out.push(Ident { name: name.into(), span, near: near(p) }.into());
            }
            continue;
        }
        if !"=<>!~+-*/%^&|@.,;:#$?'".contains(ch) {
            return fail(&format!("unknown start of token: {ch}"));
        }
        p += 1;
        let next = first(p);
        let joint = if ch == '\'' { is_start(next) } else { "=<>!~+-*/%^&|@.,;:#$?".contains(next) && next != '\0' && !text[p..].starts_with("//") && !text[p..].starts_with("/*") };
        out.push(Punct { ch, spacing: if joint { Spacing::Joint } else { Spacing::Alone }, span: if ch == '|' { span() } else { Span(0) }, near: near(p) }.into());
    }
    let l = levels.pop().unwrap();
    if !levels.is_empty() {
        return fail("an opening delimiter without its end");
    }
    Ok(TokenStream(Rc::new(l.out)))
}


// The program.

pub enum Macro {
    Bang(fn(TokenStream) -> TokenStream),
    Derive(fn(TokenStream) -> TokenStream),
    Attribute(fn(TokenStream, TokenStream) -> TokenStream),
}

thread_local!(static SET: RefCell<HashMap<String, Option<String>>> = RefCell::default());

/// Answers calls until the input ends. A line `env N` is followed by N bytes of `name=value\0`, and
/// a line `call K N M` by N bytes for an attribute's arguments and M for the item. An answer is a line
/// `=ftlr N M K`, N bytes of text and M spans; K numbers were given to what came.
// Diagnostics, which only a nightly rustc has.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Level {
    Error,
    Warning,
    Note,
    Help,
}

pub trait MultiSpan {
    fn into_spans(self) -> Vec<Span>;
}

impl MultiSpan for Span {
    fn into_spans(self) -> Vec<Span> {
        vec![self]
    }
}

impl MultiSpan for Vec<Span> {
    fn into_spans(self) -> Vec<Span> {
        self
    }
}

impl MultiSpan for &[Span] {
    fn into_spans(self) -> Vec<Span> {
        self.to_vec()
    }
}

#[derive(Clone, Debug)]
pub struct Diagnostic {
    level: Level,
    message: String,
    spans: Vec<Span>,
    children: Vec<Diagnostic>,
}

pub struct Children<'a>(std::slice::Iter<'a, Diagnostic>);

impl<'a> Iterator for Children<'a> {
    type Item = &'a Diagnostic;
    fn next(&mut self) -> Option<&'a Diagnostic> {
        self.0.next()
    }
}

macro_rules! children {
    ($($spanned:ident $plain:ident $level:ident),*) => {
        impl Diagnostic {
            $(pub fn $spanned<S: MultiSpan, T: Into<String>>(mut self, spans: S, message: T) -> Diagnostic {
                self.children.push(Diagnostic::spanned(spans, Level::$level, message));
                self
            }
            pub fn $plain<T: Into<String>>(mut self, message: T) -> Diagnostic {
                self.children.push(Diagnostic::new(Level::$level, message));
                self
            })*
        }
        impl Span {
            $(pub fn $plain<T: Into<String>>(self, message: T) -> Diagnostic {
                Diagnostic::spanned(self, Level::$level, message)
            })*
        }
    };
}
children!(span_error error Error, span_warning warning Warning, span_note note Note, span_help help Help);

impl Diagnostic {
    pub fn new<T: Into<String>>(level: Level, message: T) -> Diagnostic {
        Diagnostic { level, message: message.into(), spans: vec![], children: vec![] }
    }
    pub fn spanned<S: MultiSpan, T: Into<String>>(spans: S, level: Level, message: T) -> Diagnostic {
        Diagnostic { level, message: message.into(), spans: spans.into_spans(), children: vec![] }
    }
    pub fn level(&self) -> Level {
        self.level
    }
    pub fn set_level(&mut self, level: Level) {
        self.level = level;
    }
    pub fn message(&self) -> &str {
        &self.message
    }
    pub fn set_message<T: Into<String>>(&mut self, message: T) {
        self.message = message.into();
    }
    pub fn spans(&self) -> &[Span] {
        &self.spans
    }
    pub fn set_spans<S: MultiSpan>(&mut self, spans: S) {
        self.spans = spans.into_spans();
    }
    pub fn children(&self) -> Children<'_> {
        Children(self.children.iter())
    }
    /// An error becomes the result of the macro, and all else is only shown.
    pub fn emit(self) {
        let mut text = self.message;
        for c in &self.children {
            text += &format!("\n  = {}: {}", format!("{:?}", c.level).to_lowercase(), c.message);
        }
        if self.level == Level::Error {
            ERRORS.with_borrow_mut(|e| e.push(text));
        } else {
            eprintln!("{}: {text}", format!("{:?}", self.level).to_lowercase());
        }
    }
}

thread_local! {
    static ERRORS: RefCell<Vec<String>> = const { RefCell::new(vec![]) };
}

pub fn serve(all: &[(&str, Macro)]) {
    let mut input = std::io::stdin().lock();
    let mut line = String::new();
    loop {
        line.clear();
        if input.read_line(&mut line).unwrap_or(0) == 0 {
            return;
        }
        let words: Vec<&str> = line.split_whitespace().collect();
        let number = |k: usize| words[k].parse::<usize>().unwrap();
        let mut text = |n: usize| {
            let mut b = vec![0; n];
            input.read_exact(&mut b).unwrap();
            String::from_utf8(b).unwrap()
        };
        if words[0] == "env" {
            let new = text(number(1));
            let (dir, new) = new.split_once('\0').unwrap();
            let _ = std::env::set_current_dir(dir);
            SET.with_borrow_mut(|old| {
                for (k, v) in old.drain() {
                    // SAFETY: there is one thread.
                    unsafe {
                        match v {
                            Some(v) => std::env::set_var(k, v),
                            None => std::env::remove_var(k),
                        }
                    }
                }
                for (k, v) in new.split('\0').filter_map(|l| l.split_once('=')) {
                    old.insert(k.into(), std::env::var(k).ok());
                    // SAFETY: as above.
                    unsafe { std::env::set_var(k, v) };
                }
            });
            continue;
        }
        let (args, item) = (text(number(2)), text(number(3)));
        // The arguments of an attribute have the numbers after those of the item.
        let mut n = 0;
        let item = lex(&item, Some(&mut n)).unwrap();
        let args = lex(&args, Some(&mut n)).unwrap();
        let mut made = match &all[number(1)].1 {
            Macro::Bang(f) | Macro::Derive(f) => f(item),
            Macro::Attribute(f) => f(args, item),
        };
        let errors = ERRORS.take();
        if !errors.is_empty() {
            made = format!("::core::compile_error! {{ {:?} }}", errors.join("\n")).parse().unwrap();
        }
        let mut p = Printer::default();
        p.stream(&made);
        let mut answer = format!("\n=ftlr {} {} {n}\n{}", p.text.len(), p.spans.len(), p.text).into_bytes();
        answer.extend(p.spans.iter().flat_map(|s| s.to_le_bytes()));
        let mut out = std::io::stdout().lock();
        out.write_all(&answer).unwrap();
        out.flush().unwrap();
    }
}
