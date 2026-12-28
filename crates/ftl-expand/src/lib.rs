//! Loads crates: finds their files, applies `cfg` and expands macros, for all crates of a program in
//! one process.
//!
//! Approximations, until names are resolved properly: a macro that is not in textual scope is
//! looked up by its last name among those that the crate and its dependencies define.

pub mod asm;
mod derive;
mod procs;
pub mod recorded;
pub mod rules;
mod spaces;
mod written;

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use ftl_syntax::lex::{DOC, EOF, IDENT, LIFETIME, TEXT, kw};
use ftl_syntax::{As, Ast, Event, Kind, Names, Tokens, What, parse_file, parse_tokens};
use procs::{Found, Placed, Sort, Wanted};
use rules::{Call, Out, Rule, text_of};

#[derive(Default, Clone)]
pub struct Unit {
    pub name: String,
    pub root: PathBuf,
    pub edition: u32,
    /// Name and value.
    pub cfg: Vec<(String, Option<String>)>,
    pub env: Vec<(String, String)>,
    /// Where cargo starts the compiler for it.
    pub dir: String,
    /// Name in this crate, and index among the loaded crates.
    pub deps: Vec<(String, usize)>,
    /// The program of a crate of procedural macros.
    pub server: Option<PathBuf>,
    /// It is a crate of procedural macros, and not only their declarations.
    pub makes_macros: bool,
    /// Its `#[test]` functions are wanted.
    pub test: bool,
    /// Arithmetic that overflows is an error.
    pub overflow_checks: bool,
}

pub struct Crate {
    pub unit: Unit,
    pub root: u32,
    /// All of its trees: files and expansions.
    pub asts: std::ops::Range<u32>,
    cfg: HashMap<u32, Vec<Option<String>>>,
    pub macros: HashMap<u32, u32>,
    /// The last one of a name in each module.
    defined: HashMap<(u32, u32), u32>,
    /// The macros that each module has, also those that were not read yet.
    defines: std::collections::HashSet<(u32, u32)>,
    /// The modules in files of their own, also those that were not read yet.
    files: std::collections::HashSet<(u32, u32)>,
    /// Those of them that other crates can name: not a `macro_rules!` without `#[macro_export]`.
    pub open: HashMap<u32, u32>,
    /// What `use a as b` renames, from `b` to `a`.
    renamed: HashMap<u32, u32>,
    /// The last names of all `use`.
    used: std::collections::HashSet<u32>,
    imports: procs::Imports<u32>,
    /// The paths of `use path::*`.
    globs: Vec<Vec<u32>>,
    /// Those of both that are `pub`, which others see.
    given: procs::Imports<u32>,
    given_globs: Vec<Vec<u32>>,
    /// The modules by their parent and name, and their parents. The root is 0.
    modules: HashMap<(u32, u32), u32>,
    parents: Vec<u32>,
    /// The imports of each module by name, where 0 stands for globs, and who sees them.
    placed: HashMap<(u32, u32), Vec<Placed>>,
    /// The crates of `#[macro_use] extern crate`.
    macro_use: Vec<String>,
    /// The libraries of `#[link(name = "..")]`.
    pub links: Vec<String>,
    /// Names that `use` takes from the crate itself.
    own: std::collections::HashSet<u32>,
    /// `$crate` in its macros.
    pub itself: u32,
}

struct Macro {
    ast: u32,
    open: u32,
    krate: u32,
    builtin: bool,
    /// Whether other modules see it without `use`.
    exported: bool,
    /// `#[macro_export(local_inner_macros)]`: the macros that it calls are those of its crate.
    inner: bool,
    rules: Option<Rc<Vec<Rule>>>,
    /// What a procedural macro is for, and its number among those of its crate.
    procedural: Option<(Sort, u32)>,
    /// The attributes that a `#[derive]` reads itself.
    helpers: Vec<u32>,
}

#[derive(Clone, PartialEq)]
struct Scoped {
    name: u32,
    id: u32,
    ast: u32,
    end: u32,
}

/// `Session::made_by` for the result of `#[derive]`.
pub const DERIVED: u32 = u32::MAX - 1;

/// Where the tokens being read are.
#[derive(Clone)]
struct Place {
    krate: usize,
    /// The directory in which `mod name;` looks.
    dir: PathBuf,
    /// The directory of the file, for `#[path]` and `include!`.
    here: PathBuf,
    /// Inside `mod x { }`, where `#[path]` starts at the module's directory.
    nested: bool,
    depth: u32,
    /// The module, as in `Crate::modules`.
    module: u32,
}

pub struct Session {
    /// Whether the library is one for programs with overflow checks: some of its functions do as the
    /// program that uses them does.
    pub checked: bool,
    pub names: Names,
    /// The text of all files.
    pub text: String,
    /// The directory of the file that `include!` just read.
    included_from: Option<PathBuf>,
    /// The directory that the names of files are shown without.
    pub base: Option<PathBuf>,
    /// Where lines start, by file.
    lines: std::cell::RefCell<HashMap<usize, Vec<u32>>>,
    /// Where each file's text starts.
    pub files: Vec<(u32, PathBuf)>,
    /// The files that each crate is made of, with included ones.
    pub read: std::cell::RefCell<BTreeSet<(usize, PathBuf)>>,
    /// Variables that a crate asked for and cargo did not set for it.
    pub asked: std::cell::RefCell<BTreeSet<(usize, String)>>,
    pub asts: Vec<Ast>,
    /// The macro that wrote each tree, or `u32::MAX`.
    pub made_by: Vec<u32>,
    /// For tokens of a macro that an outer macro put in its definition: the tree they are in and
    /// the mark they had before.
    pub mixed: Vec<(u32, u32)>,
    late: bool,
    depth_limit: u32,
    endless: bool,
    pub read_as: Vec<As>,
    /// Parts of each tree that `cfg` removed, as ranges of tokens in order.
    pub dead: Vec<Vec<(u32, u32)>>,
    /// The tree that a macro call or `mod name;` stands for.
    /// For an item with `#[derive]`, the impls.
    pub inside: HashMap<(u32, u32), u32>,
    /// The other way round: the tree and node of the call that a tree is from.
    pub outside: HashMap<u32, (u32, u32)>,
    /// The parts of the text that procedural macros made.
    pub made: Vec<(u32, u32)>,
    /// The editions of those parts, each from a place on; 0 where a part ends.
    editions: Vec<(u32, u32)>,
    pub crates: Vec<Crate>,
    pub errors: Vec<String>,
    macros: Vec<Macro>,
    scope: Vec<Scoped>,
    /// Calls whose macro is not known yet.
    /// Macro calls that wait for a definition, with the `macro_rules!` around them.
    later: Vec<(u32, Event, Place, Rc<Vec<Scoped>>)>,
    /// The last of those.
    around: Rc<Vec<Scoped>>,
    /// `#[link_name = name!(..)]` whose macro is not known yet: the tree and the token.
    named: Vec<(u32, u32)>,
    /// The functions with `#[test]` or `#[bench]`, by tree and node, of crates that want them.
    pub tests: std::collections::HashSet<(u32, u32)>,
    imports: procs::Imports<(u32, u32)>,
    /// The paths of `use path::*` in each tree.
    globs: HashMap<u32, Vec<Vec<u32>>>,
    /// What `enter` found out about crates that are complete.
    entered: std::cell::RefCell<HashMap<(usize, u32), Option<usize>>>,
    /// The names of all procedural attributes.
    attribute_names: std::collections::HashSet<u32>,
    servers: HashMap<usize, procs::Server>,
    words: Words,
    /// The names `__s0`, `__s1`.. in the text of derives.
    splices: HashMap<u32, usize>,
    pub expansions: usize,
    /// Each `global_asm!`: the crate, the tree, and the opening bracket.
    pub global_asm: Vec<(usize, u32, u32)>,
    /// The trees that `include!` read from files.
    from_files: std::collections::HashSet<u32>,
}

macro_rules! words {
    ($($n:ident)*) => {
        #[allow(non_snake_case)]
        struct Words { $($n: u32),* }
        impl Words {
            fn new(names: &mut Names) -> Self {
                Words { $($n: names.intern(stringify!($n).trim_start_matches("w_").as_bytes())),* }
            }
        }
    };
}
words!(derive derive_const repr packed w_default __core cfg cfg_attr all any not doc path macro_use test bench rustc_builtin_macro macro_export w_true w_false ftl_proc r#try link link_name export_name link_section);

impl Default for Session {
    fn default() -> Self {
        let mut names = Names::default();
        let words = Words::new(&mut names);
        Session {
            checked: false,
            names,
            words,
            text: String::new(),
            files: vec![],
            read: Default::default(),
            asked: Default::default(),
            asts: vec![],
            made_by: vec![],
            mixed: vec![],
            late: false,
            depth_limit: MAX_DEPTH,
            endless: false,
            read_as: vec![],
            dead: vec![],
            inside: HashMap::new(),
            outside: HashMap::new(),
            made: vec![],
            editions: vec![],
            crates: vec![],
            errors: vec![],
            macros: vec![],
            scope: vec![],
            included_from: None,
            base: None,
            lines: Default::default(),
            later: vec![],
            around: Default::default(),
            named: vec![],
            tests: Default::default(),
            imports: HashMap::new(),
            globs: HashMap::new(),
            entered: Default::default(),
            attribute_names: Default::default(),
            servers: HashMap::new(),
            splices: HashMap::new(),
            expansions: 0,
            global_asm: vec![],
            from_files: Default::default(),
        }
    }
}

/// How the functions begin that stand for `global_asm!` with operands.
pub const GLOBAL_ASM: &str = "__ftlr_global_asm_";

/// How deeply macros may be nested, unless the crate has another `recursion_limit`.
const MAX_DEPTH: u32 = 128;

/// The name before the opening bracket of a macro call.
fn ast_name(ast: &Ast, open: u32) -> u32 {
    ast.tokens.data[open as usize - 2]
}

impl Session {
    pub fn load(&mut self, unit: Unit) -> usize {
        let k = self.crates.len();
        let mut cfg: HashMap<u32, Vec<Option<String>>> = HashMap::new();
        for (name, value) in &unit.cfg {
            cfg.entry(self.names.intern(name.as_bytes())).or_default().push(value.clone());
        }
        let itself = self.names.intern(format!("$crate{k}").as_bytes());
        let from = self.asts.len() as u32;
        let root = unit.root.clone();
        self.crates.push(Crate {
            unit,
            root: from,
            asts: from..from,
            cfg,
            macros: HashMap::new(),
            defined: HashMap::new(),
            defines: Default::default(),
            files: Default::default(),
            open: HashMap::new(),
            renamed: HashMap::new(),
            used: Default::default(),
            imports: HashMap::new(),
            globs: vec![],
            given: HashMap::new(),
            given_globs: vec![],
            placed: HashMap::new(),
            modules: HashMap::new(),
            parents: vec![0],
            macro_use: vec![],
            links: vec![],
            own: Default::default(),
            itself,
        });
        let dir = root.parent().unwrap_or(Path::new("")).to_path_buf();
        let place = Place { krate: k, here: dir.clone(), dir, nested: false, depth: 0, module: 0 };
        self.scope.clear();
        // What a crate before this one defined is only there by path.
        self.scope.clear();
        self.late = false;
        let krate = self.crates.len() - 1;
        match self.file(&root, As::Items, krate) {
            Ok(a) => {
                self.endless = false;
                self.depth_limit = self.recursion_limit(a).unwrap_or(MAX_DEPTH);
                self.crates[k].macro_use = self.macro_use(a);
                self.process(a, place);
            }
            Err(e) => {
                self.errors.push(e);
                // Something for the crate to be: nothing.
                let ast = parse_file("", self.text.len() as u32, As::Items, false, &mut self.names).unwrap_or_else(|_| unreachable!());
                self.add(ast, As::Items);
            }
        }
        // Macros that are used by path before their definition is read.
        self.late = false;
        loop {
            let later = std::mem::take(&mut self.later);
            let before = later.len();
            for (a, e, place, scope) in later {
                self.scope.clone_from(&scope);
                self.call(a, e, place);
            }
            self.scope.clear();
            if self.later.is_empty() || self.late && self.later.len() == before {
                break;
            }
            // From now on names may mean what the crate does not say itself.
            self.late |= self.later.len() == before;
        }
        for (a, e, ..) in std::mem::take(&mut self.later) {
            let n = self.asts[a as usize].nodes[e.node as usize];
            let t = &self.asts[a as usize].tokens;
            let path: Vec<&str> = Session::path_at(t, n.tok as usize).iter().map(|&k| self.names.get(k)).collect();
            let what = format!("unknown macro `{}`", path.join("::"));
            self.error(a, n.tok, &what);
        }
        // Now the macros in the values of attributes are known.
        for (a, at) in std::mem::take(&mut self.named) {
            if !self.value_of_attribute(k, a, at as usize) {
                self.error(a, at, "the value of this attribute is not known");
            }
        }
        self.crates[k].asts.end = self.asts.len() as u32;
        k
    }
    /// Puts the text in the place of `concat!(..)` or another macro.
    fn value_of_attribute(&mut self, krate: usize, a: u32, at: usize) -> bool {
        let Some(text) = self.fixed_text(krate, a, &mut at.clone(), 0) else { return false };
        let t = &mut self.asts[a as usize].tokens;
        (t.kind[at], t.start[at]) = (TEXT, self.text.len() as u32);
        // As it was written, with what is escaped.
        self.text += &format!("\"{text}\" ");
        true
    }

    /// Makes room for more before an image is made: one `part`th of what there is.
    pub fn reserve(&mut self, part: usize) {
        // Processes do not go into an image.
        self.servers.clear();
        self.imports.reserve(self.imports.len() / part);
        self.names.reserve(part);
        self.text.reserve(self.text.len() / part);
        self.files.reserve(self.files.len() / part);
        self.asts.reserve(self.asts.len() / part);
        self.made_by.reserve(self.made_by.len() / part);
        self.mixed.reserve(self.mixed.len() / part);
        self.read_as.reserve(self.read_as.len() / part);
        self.dead.reserve(self.dead.len() / part);
        self.inside.reserve(self.inside.len() / part);
        self.outside.reserve(self.outside.len() / part);
        self.macros.reserve(self.macros.len() / part);
    }

    /// File, line, column and message.
    fn error(&mut self, a: u32, tok: u32, what: &str) {
        let (place, from) = self.place(a, tok);
        self.errors.push(format!("{place}: {what}{from}"));
    }
    /// Where a token was written, and which macro call wrote it if one did.
    pub fn place(&self, a: u32, tok: u32) -> (String, String) {
        let made = |at: u32| self.made.partition_point(|m| m.0 <= at).checked_sub(1).is_some_and(|k| at < self.made[k].1);
        // The nearest token that is from a file.
        let at = |a: u32, tok: u32| {
            let t = &self.asts[a as usize].tokens;
            (tok as usize..t.len()).map(|k| t.start[k]).find(|&s| (s as usize) < self.text.len()).unwrap_or(0)
        };
        let (mut b, mut call) = (a, None);
        let mut here = at(a, tok);
        while let Some(&(c, x)) = self.outside.get(&b)
            && self.asts[c as usize].nodes[x as usize].kind != Kind::Mod
        {
            let n = self.asts[c as usize].nodes[x as usize];
            // The text that a procedural macro makes is in no file.
            if made(here) {
                here = at(c, n.tok);
            }
            (b, call) = (c, Some((c, n)));
        }
        let from = call.map_or(String::new(), |(c, n)| {
            let path: Vec<&str> = Session::path_at(&self.asts[c as usize].tokens, n.tok as usize).iter().map(|&k| self.names.get(k)).collect();
            format!(" (from `{}` at {})", path.join("::"), self.locate(at(c, n.tok)))
        });
        (self.locate(here), from)
    }
    /// `file:line`, or `?` for a token that is in no file.
    pub fn locate(&self, at: u32) -> String {
        if at as usize >= self.text.len() {
            return "?".into();
        }
        let k = self.files.partition_point(|f| f.0 <= at).max(1) - 1;
        let Some((base, path)) = self.files.get(k) else { return "?".into() };
        let before = &self.text[*base as usize..at as usize];
        let column = before.rsplit('\n').next().unwrap_or("").chars().count();
        format!("{}:{}:{}", self.shown(path), before.bytes().filter(|&b| b == b'\n').count() + 1, column + 1)
    }

    /// The line and column of a node, or of the outermost macro call that wrote it.
    pub fn line_column(&self, a: u32, x: u32) -> (u32, u32) {
        let at = self.written_at(a, x);
        let k = self.files.partition_point(|f| f.0 <= at).max(1) - 1;
        let Some(text) = self.files.get(k).and_then(|f| self.text.get(f.0 as usize..at as usize)) else { return (1, 1) };
        // Many places of the same file are asked for.
        let mut lines = self.lines.borrow_mut();
        let starts = lines.entry(k).or_insert_with(|| {
            let end = self.files.get(k + 1).map_or(self.text.len(), |f| f.0 as usize);
            let file = &self.text.as_bytes()[self.files[k].0 as usize..end];
            std::iter::once(0).chain(file.iter().enumerate().filter(|b| *b.1 == b'\n').map(|b| b.0 as u32 + 1)).collect()
        });
        let line = starts.partition_point(|&s| s as usize <= text.len());
        (line as u32, text[starts[line - 1] as usize..].chars().count() as u32 + 1)
    }
    /// Where a node starts in the text, or the outermost macro call in the same file that wrote it.
    fn written_at(&self, a: u32, x: u32) -> u32 {
        let mut chain = vec![(a, x)];
        while let a = chain[chain.len() - 1].0
            && let Some(&(b, y)) = self.outside.get(&a)
            && !self.from_files.contains(&a)
            && self.asts[b as usize].nodes[y as usize].kind != Kind::Mod
        {
            chain.push((b, y));
        }
        // What is in the arguments of that call has a place of its own.
        let (a, x) = chain.pop().unwrap();
        let (from, tokens) = (self.starts_at(a, x), &self.asts[a as usize].tokens);
        let open = self.asts[a as usize].nodes[(x & !BY_TOKEN) as usize].b as usize;
        if !chain.is_empty() && matches!(tokens.kind.get(open), Some(b'(' | b'[' | b'{')) {
            let end = tokens.start[tokens.data[open] as usize];
            let inner = chain.iter().map(|&(a, x)| self.starts_at(a, x)).find(|at| (tokens.start[open]..end).contains(at));
            return inner.unwrap_or(from);
        }
        from
    }
    fn starts_at(&self, a: u32, x: u32) -> u32 {
        let ast = &self.asts[a as usize];
        let mut n = ast.nodes[(x & !BY_TOKEN) as usize];
        if n.kind == Kind::Method || x & BY_TOKEN != 0 {
            return ast.tokens.start[n.tok as usize];
        }
        use Kind as K;
        // A function starts with its first word, which may be `pub`, and not with its name.
        if n.kind == K::Fn {
            let t = &ast.tokens;
            let mut k = n.tok as usize;
            while k > 0 {
                k = match t.kind[k - 1] {
                    IDENT if [kw::fn_, kw::unsafe_, kw::extern_, kw::const_, kw::async_, kw::pub_, kw::safe_].contains(&t.data[k - 1]) => k - 1,
                    // `extern "C"`
                    TEXT if k > 1 && t.kind[k - 2] == IDENT && t.data[k - 2] == kw::extern_ => k - 2,
                    _ => break,
                };
            }
            return t.start[k];
        }
        while let K::Call
        | K::Method
        | K::Index
        | K::FieldOf
        | K::Try
        | K::Await
        | K::Cast
        | K::Mul
        | K::Div
        | K::Rem
        | K::Add
        | K::Sub
        | K::Shl
        | K::Shr
        | K::BitAnd
        | K::BitXor
        | K::BitOr
        | K::Assign
        | K::AssignOp = n.kind
        {
            n = ast.nodes[n.a as usize];
        }
        ast.tokens.start[n.tok as usize]
    }
    /// The file, line and column of a node, as panics show them.
    pub fn place_of(&self, a: u32, x: u32) -> (String, u32, u32) {
        let k = self.files.partition_point(|f| f.0 <= self.written_at(a, x)).max(1) - 1;
        let (line, column) = self.line_column(a, x);
        (self.files.get(k).map_or("?".into(), |f| self.shown(&f.1)), line, column)
    }
    /// The name of a file as rustc has it: what cargo gives it without a directory is short.
    fn shown(&self, path: &Path) -> String {
        let base = self.base.as_ref().and_then(|b| path.strip_prefix(b).ok());
        base.unwrap_or(path).display().to_string()
    }

    /// The contents of the file that `include_str!` and `include_bytes!` name, or its path.
    pub fn included(&self, krate: usize, a: u32, x: u32) -> Option<Result<Vec<u8>, PathBuf>> {
        let ast = &self.asts[a as usize];
        let path = unescaped(self.constant(krate, &ast.tokens, &mut (ast.nodes[x as usize].b as usize + 1))?);
        // Next to the file with the outermost macro call.
        let k = self.files.partition_point(|f| f.0 <= self.written_at(a, x)).checked_sub(1)?;
        let path = self.files[k].1.parent()?.join(path);
        self.read.borrow_mut().insert((krate, path.clone()));
        Some(std::fs::read(&path).map_err(|_| path))
    }
    fn file(&mut self, path: &Path, how: As, krate: usize) -> Result<u32, String> {
        let mut text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        // Also inside of literals.
        if text.contains("\r\n") {
            text = text.replace("\r\n", "\n");
        }
        let base = self.text.len() as u32;
        self.text.push_str(&text);
        self.text.push('\n');
        self.files.push((base, path.into()));
        self.read.borrow_mut().insert((krate, path.into()));
        let old = self.crates[krate].unit.edition < 2018;
        let ast = parse_file(&text, base, how, old, &mut self.names).map_err(|e| format!("{}: {}", self.locate(base + e.at), e.what))?;
        Ok(self.add(ast, how))
    }
    fn add(&mut self, mut ast: Ast, how: As) -> u32 {
        ast.shrink();
        self.asts.push(ast);
        self.dead.push(vec![]);
        self.made_by.push(u32::MAX);
        self.read_as.push(how);
        self.asts.len() as u32 - 1
    }

    // Conditions.

    fn string(&self, t: &Tokens, k: usize) -> Option<&str> {
        let s = text_of(&self.text, t.start[k]);
        let s = s.trim_start_matches('r').trim_matches('#');
        // The text may end with `\"` itself.
        (t.kind[k] == TEXT).then(|| s.strip_prefix('"').and_then(|s| s.strip_suffix('"')).unwrap_or(s))
    }
    /// The condition at token `p`, up to a `,` or closing bracket.
    pub fn holds(&self, krate: usize, t: &Tokens, p: &mut usize) -> bool {
        // `$x:expr`
        if t.kind[*p] == ftl_syntax::lex::GROUP {
            let mut q = *p + 1;
            *p = t.data[*p] as usize + 1;
            return self.holds(krate, t, &mut q);
        }
        if t.kind[*p] != IDENT {
            *p += 1;
            return false;
        }
        let name = t.data[*p];
        *p += 1;
        let w = &self.words;
        if t.kind[*p] == b'(' {
            let end = t.data[*p] as usize;
            let mut q = *p + 1;
            let mut all = true;
            let mut any = false;
            while q < end {
                let y = self.holds(krate, t, &mut q);
                all &= y;
                any |= y;
                while q < end && t.kind[q] != b',' {
                    q += 1;
                }
                q += 1;
            }
            *p = end + 1;
            return if name == w.all {
                all
            } else if name == w.any {
                any
            } else {
                name == w.not && !any
            };
        }
        if name == w.w_true || name == w.w_false {
            return name == w.w_true;
        }
        let mut value = None;
        if t.kind[*p] == b'=' && matches!(t.kind[*p + 1], TEXT | ftl_syntax::lex::GROUP) {
            let is_group = t.kind[*p + 1] != TEXT;
            value = self.string(t, *p + 1 + is_group as usize);
            *p = if is_group { t.data[*p + 1] as usize + 1 } else { *p + 2 };
        }
        self.crates[krate].cfg.get(&name).is_some_and(|v| v.iter().any(|v| v.as_deref() == value))
    }
    /// Calls `f` with the name's token of each attribute that applies, looking into `cfg_attr`.
    /// Returns false if a `cfg` does not hold.
    pub fn attributes(&self, krate: usize, a: &Ast, list: u32, mut f: impl FnMut(usize)) -> bool {
        a.list(list).iter().all(|&x| {
            let tok = a.nodes[x as usize].tok as usize;
            a.tokens.kind[tok] == DOC || self.attribute(krate, &a.tokens, tok + 1, &mut f)
        })
    }
    fn attribute(&self, krate: usize, t: &Tokens, at: usize, f: &mut dyn FnMut(usize)) -> bool {
        let w = &self.words;
        if t.kind[at] == IDENT && t.data[at] == w.cfg && t.kind[at + 1] == b'(' {
            return self.holds(krate, t, &mut (at + 2));
        }
        if t.kind[at] != IDENT || t.data[at] != w.cfg_attr {
            f(at);
            return true;
        }
        let end = t.data[at + 1] as usize;
        let mut p = at + 2;
        if !self.holds(krate, t, &mut p) {
            return true;
        }
        while p < end {
            p += 1;
            if p < end && !self.attribute(krate, t, p, f) {
                return false;
            }
            while p < end && t.kind[p] != b',' {
                p = if matches!(t.kind[p], b'(' | b'[' | b'{') { t.data[p] as usize + 1 } else { p + 1 };
            }
        }
        true
    }
    /// Also gives the items with `#[derive]` or an attribute macro, in order.
    fn find_dead(&mut self, a: u32, krate: usize, module: u32) -> Vec<Found> {
        self.note_imports(a, krate, module);
        let mut found = vec![];
        let mut unknown = vec![];
        let ast = &self.asts[a as usize];
        let mut dead = vec![];
        let (mut renamed, mut used, mut wanted) = (vec![], vec![], vec![]);
        // `#[link_name = concat!(..)]`: where the macro is.
        let mut named = vec![];
        let mut links = vec![];
        for (x, n) in ast.nodes.iter().enumerate() {
            if n.kind == Kind::UseTree && ast.tokens.kind[n.tok as usize] == IDENT {
                used.push(ast.tokens.data[n.tok as usize]);
            }
            if n.kind == Kind::UseTree && n.tok > 1 && ast.tokens.kind[n.tok as usize] == IDENT {
                let (new, old) = (ast.tokens.data[n.tok as usize], ast.tokens.data[n.tok as usize - 2]);
                if ast.tokens.data[n.tok as usize - 1] == ftl_syntax::lex::kw::as_ && ast.tokens.kind[n.tok as usize - 1] == IDENT && new != old {
                    renamed.push((new, old));
                }
            }
            if n.kind != Kind::With {
                continue;
            }
            let mut tests = false;
            let w = &self.words;
            let is_type = matches!(ast.nodes[n.b as usize].kind, Kind::Struct | Kind::Enum | Kind::Union);
            // Those of a field or a variant are for the `#[derive]` around it.
            let kind = ast.nodes[n.b as usize].kind;
            let is_item = (Kind::Fn..=Kind::MacroDef).contains(&kind) && !matches!(kind, Kind::Param | Kind::SelfParam | Kind::Field | Kind::Variant);
            let (mut traits, mut packed) = (0, false);
            let (mut others, mut attribute) = (vec![], None);
            let live = self.attributes(krate, ast, n.a, |k| {
                // The last name, for `::core::prelude::v1::derive(..)`.
                let first = k;
                let of = if ast.tokens.data[k] == ftl_syntax::lex::kw::unsafe_ && ast.tokens.kind[k + 1] == b'(' { k + 2 } else { k };
                if [w.link_name, w.export_name, w.link_section].contains(&ast.tokens.data[of]) && ast.tokens.kind[of + 1] == b'=' && matches!(ast.tokens.kind[of + 2], IDENT | b':' | ftl_syntax::lex::GROUP) {
                    named.push(of + 2);
                }
                if kind == Kind::ExternBlock && ast.tokens.data[k] == w.link && ast.tokens.kind[k + 1] == b'(' {
                    links.extend(self.linked(krate, &ast.tokens, k + 1).map(|l| (k as u32, l)));
                }
                let mut k = k;
                while is_type && ast.tokens.kind[k] != b'(' && matches!(ast.tokens.kind[k + 1], b':' | IDENT) {
                    k += 1;
                }
                // `use macro_rules_attribute::derive;`
                let replaced = ast.tokens.data[k] == w.derive && self.attribute_names.contains(&w.derive) && {
                    let path = Session::path_at(&ast.tokens, first);
                    if path.len() > 1 { !["core", "std"].contains(&self.names.get(path[0])) } else { self.imported(a, w.derive).is_some() }
                };
                if is_type && ast.tokens.kind[k] == IDENT && ast.tokens.kind[k + 1] == b'(' && [w.repr, w.derive, w.derive_const].contains(&ast.tokens.data[k]) && !replaced {
                    let inner = k + 2..ast.tokens.data[k + 1] as usize;
                    if ast.tokens.data[k] == w.repr {
                        packed |= inner.clone().any(|p| ast.tokens.kind[p] == IDENT && ast.tokens.data[p] == w.packed);
                    } else if [w.derive, w.derive_const].contains(&ast.tokens.data[k]) {
                        let mut p = inner.start;
                        while p < inner.end {
                            let path = Session::path_at(&ast.tokens, p);
                            let end = Session::path_end(&ast.tokens, p).max(p + 1);
                            if let Some(&last) = path.last() {
                                let own = derive::TRAITS.iter().position(|t| *t == self.names.get(last));
                                // `use derive_more::Debug;`
                                let other = path.len() > 1 || own.is_none() || self.imported(a, last).is_some();
                                match other.then(|| self.find_macro(krate, Some(a), &path, Sort::Derive)).flatten() {
                                    Some(m) => others.push(m),
                                    None => match own {
                                        Some(t) => traits |= 1 << t,
                                        None => unknown.push((n.b, end as u32 - 1)),
                                    },
                                }
                            }
                            p = end + 1;
                        }
                    }
                } else if is_item && attribute.is_none() && matches!(ast.tokens.kind[first], IDENT | b':') {
                    let k = first;
                    let path = Session::path_at(&ast.tokens, k);
                    let name = path.last().copied().unwrap_or(0);
                    // `test` is the usual one unless a `use` says otherwise.
                    let from_std = path.len() > 1 && ["core", "std"].contains(&self.names.get(path[0]));
                    let usual = [w.test, w.bench].contains(&name) && (from_std || path.len() == 1 && self.imported(a, name).is_none());
                    // Those before it have it as theirs.
                    let helps = path.len() == 1 && others.iter().any(|&m| self.macros[m as usize].helpers.contains(&name));
                    if !usual && !helps && (self.attribute_names.contains(&name) || self.crates[krate].renamed.contains_key(&name)
                            // `use tokio::test as another`
                            || self.crates[krate].imports.get(&name).is_some_and(|l| l.iter().any(|p| p.last().is_some_and(|n| self.attribute_names.contains(n))))) {
                        attribute = self.find_macro(krate, Some(a), &path, Sort::Attribute).map(|m| (m, k as u32));
                        if attribute.is_some() {
                            return;
                        }
                    }
                }
                // Also `#[::core::prelude::v1::test]`, which macros write, and `#[cfg_attr(test, test)]`.
                let (path, end) = (Session::path_at(&ast.tokens, first), Session::path_end(&ast.tokens, first).max(first));
                tests |= path.last().is_some_and(|l| [w.test, w.bench].contains(l)) && matches!(ast.tokens.kind[end], b']' | b')' | b',') && (path.len() == 1 || ["core", "std"].contains(&self.names.get(path[0])));
            });
            let range = (ast.nodes[ast.list(n.a)[0] as usize].tok, n.tok);
            // The token of `#`.
            let range = if ast.tokens.kind[range.0 as usize] == DOC { range } else { (range.0 - 1, range.1) };
            if let Some((m, at)) = attribute {
                found.push(Found { range, with: x as u32, node: n.b, what: Wanted::Attribute(m, at) });
            } else if traits != 0 || !others.is_empty() {
                found.push(Found { range, with: x as u32, node: n.b, what: Wanted::Derive { traits, packed, others } });
            }
            if live && tests && self.crates[krate].unit.test {
                wanted.push((a, n.b));
            } else if !live || tests {
                dead.push(range);
            }
        }
        // `pub use inner::name_internal as name;` for the crates that use this one.
        for &(new, old) in &renamed {
            if self.attribute_names.contains(&old) {
                self.attribute_names.insert(new);
            }
        }
        self.crates[krate].renamed.extend(renamed);
        self.crates[krate].used.extend(used);
        self.tests.extend(wanted);
        dead.sort_unstable_by_key(|d| (d.0, std::cmp::Reverse(d.1)));
        // Keep the outermost.
        let mut end = 0;
        dead.retain(|d| {
            d.1 > end && {
                end = d.1;
                true
            }
        });
        self.dead[a as usize] = dead;
        links.retain(|l| !self.is_dead(a, l.0));
        self.crates[krate].links.extend(links.into_iter().map(|l| l.1));
        for k in named {
            if self.is_dead(a, k as u32) {
                continue;
            }
            if !self.value_of_attribute(krate, a, k) {
                self.named.push((a, k as u32));
            }
        }
        let live = |x: u32| !self.is_dead(a, self.asts[a as usize].nodes[x as usize].tok);
        found.retain(|d| live(d.node));
        found.sort_by_key(|d| d.range.0);
        unknown.retain(|d| live(d.0));
        for (_, tok) in unknown {
            let path: Vec<&str> = Session::path_at(&self.asts[a as usize].tokens, tok as usize).iter().map(|&k| self.names.get(k)).collect();
            let what = format!("no macro found for `#[derive({})]`", path.join("::"));
            self.error(a, tok, &what);
        }
        found
    }
    /// Expands what an item asks for.
    fn item_macro(&mut self, a: u32, f: &Found, mut place: Place) {
        if self.is_dead(a, self.asts[a as usize].nodes[f.node as usize].tok) {
            return;
        }
        let tok = self.asts[a as usize].nodes[f.node as usize].tok;
        place.depth += 1;
        if self.too_deep(place.depth) {
            return self.error(a, tok, "macros nested too deeply");
        }
        self.expansions += 1;
        let (at, made) = match &f.what {
            Wanted::Attribute(m, at) => (f.with, self.attribute_procedural(*m, *at, a, f, &place).map_err(|e| format!("in an attribute: {e}"))),
            Wanted::Derive { traits, packed, others } => {
                (f.node, self.derive(a, (f.node, *traits, *packed), others, f, &place).map_err(|e| format!("in #[derive]: {e}")))
            }
        };
        match made {
            Ok(None) => {}
            Ok(Some(b)) => {
                self.inside.insert((a, at), b);
                self.outside.insert(b, (a, at));
                let known = self.scope.len();
                self.process(b, place);
                self.scope.truncate(known);
            }
            Err(e) => self.error(a, tok, &e),
        }
    }
    fn derive(&mut self, a: u32, (node, traits, packed): (u32, u32, bool), others: &[u32], f: &Found, place: &Place) -> Result<Option<u32>, String> {
        let mut out = Out::default();
        if traits != 0 {
            self.derive_own(a, (node, traits, packed), place, &mut out)?;
        }
        for &m in others {
            self.derive_procedural(m, a, f, place, &mut out)?;
        }
        out.t.end(u32::MAX);
        let made = self.parse(out.t, As::Items)?;
        if let (Some(b), true) = (made, others.is_empty()) {
            self.made_by[b as usize] = DERIVED;
        }
        Ok(made)
    }
    fn derive_own(&mut self, a: u32, (node, traits, packed): (u32, u32, bool), place: &Place, out: &mut Out) -> Result<(), String> {
        let ast = &self.asts[a as usize];
        let dead = |tok| self.is_dead(a, tok);
        let default = |list| {
            let mut y = false;
            self.attributes(place.krate, ast, list, |k| y |= ast.tokens.kind[k] == IDENT && ast.tokens.data[k] == self.words.w_default);
            y
        };
        let item = derive::Item { ast, names: &self.names, node, traits, packed, dead: &dead, default: &default };
        let (text, splices) = derive::derive(&item).ok_or("this item cannot have #[derive]")?;
        self.write(a, &text, &splices, out)
    }
    /// A variable that `env!` sees.
    pub fn env(&self, krate: usize, name: &str) -> Option<String> {
        let own = self.crates[krate].unit.env.iter().find(|e| e.0 == name).map(|e| e.1.clone());
        if own.is_none() {
            self.asked.borrow_mut().insert((krate, name.into()));
        }
        // The build script of `std` sets this one.
        own.or_else(|| (name == "STD_ENV_ARCH").then(|| "x86_64".into())).or_else(|| outside(name))
    }
    /// Adds text to `out`, with tokens of `a` in place of `__s0`, `__s1`.. and the crate `core` for `__core`.
    fn write(&mut self, a: u32, text: &str, splices: &[std::ops::Range<usize>], out: &mut Out) -> Result<(), String> {
        let base = self.text.len() as u32;
        let made = ftl_syntax::lex::lex(text, base, &mut self.names).map_err(|e| e.what)?;
        self.text.push_str(text);
        self.text.push('\n');
        while self.splices.len() < splices.len() {
            let name = format!("__s{}", self.splices.len());
            let name = self.names.intern(name.as_bytes());
            self.splices.insert(name, self.splices.len());
        }
        let core = self.crates.iter().find(|c| c.unit.name == "core").map_or(self.words.__core, |c| c.itself);
        let ast = &self.asts[a as usize];
        for k in 0..made.len() {
            let name = if made.kind[k] == IDENT { made.data[k] } else { u32::MAX };
            if made.kind[k] == EOF {
                break;
            } else if name == self.words.__core {
                out.push(IDENT, made.start[k], core, 0);
            } else if let Some(&s) = self.splices.get(&name) {
                out.copy(&ast.tokens, splices[s].clone(), None);
            } else {
                out.push(made.kind[k], made.start[k], made.data[k], 0);
            }
        }
        Ok(())
    }
    pub fn is_dead(&self, a: u32, tok: u32) -> bool {
        let d = &self.dead[a as usize];
        let k = d.partition_point(|d| d.0 <= tok);
        k > 0 && tok < d[k - 1].1
    }

    // Macros.

    /// Goes through a tree in the order of its source, so that macros are defined before use.
    fn process(&mut self, a: u32, mut place: Place) {
        let mut items = self.find_dead(a, place.krate, place.module).into_iter().peekable();
        let events = std::mem::take(&mut self.asts[a as usize].events);
        let mut dirs = vec![];
        for e in &events {
            let ast = &self.asts[a as usize];
            let tok = if e.what == What::Open { e.node } else { ast.nodes[e.node as usize].tok };
            while let Some(f) = items.next_if(|f| f.range.0 <= tok) {
                self.item_macro(a, &f, place.clone());
            }
            let ast = &self.asts[a as usize];
            if e.what != What::Close {
                while self.scope.last().is_some_and(|s| s.ast == a && s.end < tok) {
                    self.scope.pop();
                }
            }
            if self.is_dead(a, tok) {
                continue;
            }
            match e.what {
                What::Open => {
                    let name = self.names.get(ast.tokens.data[tok as usize]).trim_start_matches("r#").to_string();
                    let (dir, _) = self.module_attrs(place.krate, a, e.attrs);
                    dirs.push((place.dir.clone(), place.nested, place.module));
                    place.nested = true;
                    let word = ast.tokens.data[tok as usize];
                    place.module = self.crates[place.krate].module(place.module, word);
                    place.dir = place.dir.join(dir.unwrap_or(name));
                }
                What::Close => (place.dir, place.nested, place.module) = dirs.pop().unwrap(),
                What::File => self.module(a, *e, &place),
                What::Def => self.define(a, *e, &place),
                What::Call(_) => self.call(a, *e, place.clone()),
            }
        }
        for f in items {
            self.item_macro(a, &f, place.clone());
        }
        self.asts[a as usize].events = events;
    }
    /// The `#[path]` of a module, and whether it has `#[macro_use]`.
    fn module_attrs(&self, krate: usize, a: u32, attrs: u32) -> (Option<String>, bool) {
        let ast = &self.asts[a as usize];
        let (mut path, mut shared) = (None, false);
        self.attributes(krate, ast, attrs, |k| {
            if ast.tokens.kind[k] == IDENT && ast.tokens.data[k] == self.words.path && ast.tokens.kind[k + 1] == b'=' {
                path = self.string(&ast.tokens, k + 2).map(Into::into);
            }
            shared |= ast.tokens.data[k] == self.words.macro_use;
        });
        (path, shared)
    }
    fn module(&mut self, a: u32, e: Event, place: &Place) {
        let ast = &self.asts[a as usize];
        let tok = ast.nodes[e.node as usize].tok;
        let name = ast.tokens.data[tok as usize];
        let module = self.crates[place.krate].module(place.module, name);
        let name = self.names.get(name).trim_start_matches("r#").to_string();
        let (path, shared) = self.module_attrs(place.krate, a, e.attrs);
        let (file, dir) = match path {
            Some(p) => {
                let file = if place.nested { place.dir.join(p) } else { place.here.join(p) };
                let dir = file.parent().unwrap().to_path_buf();
                (file, dir)
            }
            None => {
                let flat = place.dir.join(format!("{name}.rs"));
                let file = if flat.exists() { flat } else { place.dir.join(&name).join("mod.rs") };
                (file, place.dir.join(&name))
            }
        };
        let known = self.scope.len();
        match self.file(&file, As::Items, place.krate) {
            Ok(b) => {
                self.inside.insert((a, e.node), b);
                self.outside.insert(b, (a, e.node));
                let here = file.parent().unwrap().to_path_buf();
                self.process(b, Place { krate: place.krate, dir, here, nested: false, depth: place.depth, module });
                if shared { self.adopt(b, a, e.end, known) } else { self.scope.truncate(known) }
            }
            Err(m) => self.errors.push(m),
        }
    }
    /// Makes the macros that tree `b` defined visible after the place in `a` where it stands.
    fn adopt(&mut self, b: u32, a: u32, end: u32, known: usize) {
        let from = self.scope[known.min(self.scope.len())..].iter().position(|s| s.ast == b).map(|k| k + known);
        if let Some(from) = from {
            let last = self.asts[b as usize].tokens.len() as u32;
            let mut k = 0;
            self.scope.retain_mut(|s| {
                k += 1;
                if k <= from || s.ast != b {
                    return true;
                }
                s.ast = a;
                let whole = s.end >= last;
                s.end = end;
                whole
            });
        }
    }
    fn define(&mut self, a: u32, e: Event, place: &Place) {
        let ast = &self.asts[a as usize];
        let n = ast.nodes[e.node as usize];
        let name = ast.tokens.data[n.tok as usize];
        let (mut builtin, mut exported, mut inner) = (false, false, false);
        let (mut procedural, mut helpers) = (None, vec![]);
        self.attributes(place.krate, ast, e.attrs, |k| {
            builtin |= ast.tokens.data[k] == self.words.rustc_builtin_macro;
            exported |= ast.tokens.data[k] == self.words.macro_export;
            inner |= ast.tokens.data[k] == self.words.macro_export
                && ast.tokens.kind[k + 1] == b'('
                && self.names.get(ast.tokens.data[k + 2]) == "local_inner_macros";
            if ast.tokens.data[k] == self.words.ftl_proc {
                let sort = match self.names.get(ast.tokens.data[k + 2]) {
                    "derive" => Sort::Derive,
                    "attribute" => Sort::Attribute,
                    _ => Sort::Bang,
                };
                procedural = Some((sort, text_of(&self.text, ast.tokens.start[k + 4]).parse().unwrap_or(0)));
                helpers = (k + 5..ast.tokens.data[k + 1] as usize).filter(|&k| ast.tokens.kind[k] == IDENT).map(|k| ast.tokens.data[k]).collect();
            }
        });
        // `macro name` and not `macro_rules! name`.
        let by_path = ast.tokens.kind[n.tok as usize - 1] != b'!';
        let id = self.macros.len() as u32;
        self.macros.push(Macro { ast: a, open: n.b, krate: place.krate as u32, builtin, exported, inner, rules: None, procedural, helpers });
        if matches!(procedural, Some((Sort::Attribute, _))) {
            self.attribute_names.insert(name);
        }
        self.scope.push(Scoped { name, id, ast: a, end: e.end });
        self.crates[place.krate].defined.insert((place.module, name), id);
        self.crates[place.krate].macros.insert(name, id);
        if exported || builtin || procedural.is_some() {
            self.crates[place.krate].open.insert(name, id);
        } else if by_path {
            self.crates[place.krate].open.entry(name).or_insert(id);
        }
    }
    fn lookup(&self, krate: usize, module: u32, tree: u32, path: u32) -> Option<u32> {
        let a = &self.asts[tree as usize];
        let of = |s: u32| a.tokens.data[a.nodes[s as usize].tok as usize];
        let list = a.list(a.nodes[path as usize].a);
        let name = of(*list.last()?);
        // `try!` of old code is `r#try!`.
        let name = if self.names.get(name) == "try" { self.words.r#try } else { name };
        let by_name = |k: usize| {
            let c = &self.crates[k];
            let known = if k == krate { &c.macros } else { &c.open };
            known.get(&name).copied().or_else(|| {
                // `pub use other::assert as name;` where the crate may have an `assert` of its own.
                let old = c.renamed.get(&name)?;
                self.find_macro(k, None, &[name], Sort::Bang).or_else(|| known.get(old).copied())
            })
        };
        // It may only pass on what one of its dependencies defines.
        let from = |k: usize| by_name(k).or_else(|| self.crates[k].unit.deps.iter().find_map(|d| by_name(d.1)));
        let c = &self.crates[krate];
        if let [first, _, ..] = list {
            let whole: Vec<u32> = list.iter().map(|&s| of(s)).collect();
            if let Some(m) = self.exactly(krate, &whole, Sort::Bang) {
                return Some(m);
            }
            // `super::types::name!`, where there may be a macro of that name here too.
            if matches!(self.names.get(whole[0]), "self" | "super") {
                match self.macro_path((krate, module), &whole, Sort::Bang, &mut Default::default()) {
                    None if !self.late => return None,
                    None => {}
                    found => return found,
                }
            }
            let first = self.names.get(of(*first));
            if let Some(k) = first.strip_prefix("$crate") {
                let k = k.parse().ok()?;
                // `$crate::module::name` is not the exported macro, which is at the root.
                if list.len() > 2 {
                    // `pub use other_crate as module;`
                    let path: Vec<u32> = list[1..].iter().map(|&s| of(s)).collect();
                    let to = self.crate_of(k, &path);
                    // `pub use core::mem;` in a module.
                    let to = if to == k { self.crate_of(k, &path[path.len() - 2..]) } else { to };
                    let m = if to != k { from(to) } else { self.brought_in(k, name) };
                    if let Some(m) = m {
                        return Some(m);
                    }
                }
                return from(k);
            }
            // `crate::name!`, whose definition may not have been read yet.
            if matches!(first, "crate" | "self" | "super") && list.len() == 2 && !self.late && by_name(krate).is_none() {
                return None;
            }
            // `module::some_crate::name!`, where that module has a `pub use ::some_crate`.
            if list.len() > 2
                && let before = self.names.get(of(list[list.len() - 2]))
                && let Some(d) = c.unit.deps.iter().find(|d| d.0 == before)
                && let Some(m) = from(d.1)
            {
                return Some(m);
            }
            if let Some(d) = c.unit.deps.iter().find(|d| d.0 == first) {
                return from(d.1).or_else(|| self.deep(krate, &list.iter().map(|&s| of(s)).collect::<Vec<_>>(), Sort::Bang, &mut vec![]));
            }
            // `extern crate serde as _serde;`
            let path: Vec<u32> = list.iter().map(|&s| of(s)).collect();
            let to = self.crate_of(krate, &path);
            if to != krate
                && let Some(m) = by_name(to)
            {
                return Some(m);
            }
        } else if let Some(s) = self.scope.iter().rev().find(|s| s.name == name) {
            return Some(s.id);
        } else if self.imported(tree, name).is_some() || c.imports.contains_key(&name) {
            // `use crate::module::name;` for a module that was not read yet.
            if !self.late
                && let Some(paths) = self.imported(tree, name)
                && paths.iter().any(|p| p.len() > 2 && self.names.get(p[0]) == "crate" && self.exactly(krate, p, Sort::Bang).is_none())
            {
                return None;
            }
            // `use super::module::name;`, also where another module has a macro of that name.
            let near = |p: &[u32]| p.len() > 1 && matches!(self.names.get(p[0]), "self" | "super");
            if let Some(paths) = c.placed.get(&(module, name)).filter(|paths| paths.iter().any(|p| near(&p.0))) {
                let find = |p: &[u32]| self.macro_path((krate, module), p, Sort::Bang, &mut Default::default());
                match paths.iter().filter(|p| near(&p.0)).find_map(|p| find(&p.0)) {
                    None if !self.late => return None,
                    None => {}
                    found => return found,
                }
            }
            // `use tokio::pin;` in one module of a file, and `use std::pin::pin;` in another.
            if self.imported(tree, name).is_some_and(|p| p.len() > 1)
                && let Some(paths) = c.placed.get(&(module, name))
                && let Some(id) = paths.iter().find_map(|p| self.by_path(krate, &p.0, Sort::Bang, &mut vec![]))
            {
                return Some(id);
            }
            // `use quote::quote;`
            if let Some(id) = self.find_macro(krate, Some(tree), &[name], Sort::Bang)
                && {
                    let from_others = c.imports[&name].iter().any(|p| p.len() > 1 && self.crate_of(krate, p) != krate);
                    let m = &self.macros[id as usize];
                    // Not one that a function elsewhere has for itself, nor one of some other crate
                    // where `use super::format;` means a function.
                    if m.krate as usize == krate { self.imported(tree, name).is_some() || m.exported || !from_others } else { from_others }
                }
            {
                return Some(id);
            }
        }
        // `macro_use` of the standard library also brings in what that passes on.
        // `proc_macro::quote` is not what `#[macro_use] extern crate quote;` means.
        let others = || {
            let is_other = |k: usize| self.crates[k].unit.name != "proc_macro";
            let deps = || c.unit.deps.iter().map(|d| d.1);
            // What `#[macro_use] extern crate` brings, then the standard library, then what a `use` may
            // have brought from anywhere.
            let used = || c.unit.deps.iter().filter(|d| c.macro_use.contains(&d.0));
            let brought = || used().find_map(|d| by_name(d.1)).or_else(|| used().find_map(|d| from(d.1)));
            // Without a `use` these are only those with `#[macro_export]`, not `core::panic::const_assert`.
            let everywhere = |k: usize| by_name(k).filter(|&m| self.macros[m as usize].exported || self.macros[m as usize].builtin);
            let std = || deps().filter(|&k| ["std", "core", "alloc"].contains(&self.crates[k].unit.name.as_str())).find_map(everywhere);
            // `use other::write;` may be for a module or function of that name.
            let elsewhere =
                || c.imports.get(&name).is_some_and(|p| p.iter().all(|p| self.crate_of(krate, p) != krate)) && self.brought_in(krate, name).is_none();
            let first = || if c.used.contains(&name) && !elsewhere() { None } else { brought().or_else(std) };
            // The rest are guesses, for when no more of this crate's own are to come.
            let private = |k: usize| self.crates[k].macros.get(&name).copied();
            let any = || deps().filter(|&k| is_other(k)).find_map(by_name).or_else(|| deps().find_map(from)).or_else(|| deps().find_map(private));
            let globs = || self.macro_path((krate, module), &[name], Sort::Bang, &mut Default::default());
            first().or_else(globs).or_else(|| if self.late { brought().or_else(std).or_else(any) } else { None })
        };
        let own = by_name(krate);
        // It is the crate's own, but not read yet.
        if own.is_none() && !self.late && c.own.contains(&name) {
            return None;
        }
        // A private macro of another module, which has the name of a public one.
        if list.len() == 1 && own.is_some_and(|m| !self.macros[m as usize].exported) && (!c.used.contains(&name) || self.imported(tree, name).is_none()) {
            return others().or(own);
        }
        own.or_else(others).or_else(|| {
            if !self.late {
                return None;
            }
            let path: Vec<u32> = list.iter().map(|&s| of(s)).collect();
            self.find_macro(krate, None, &path, Sort::Bang)
        })
    }
    /// The names of all `#[macro_use] extern crate name;` in the root file.
    fn macro_use(&self, a: u32) -> Vec<String> {
        let t = &self.asts[a as usize].tokens;
        let mut all = vec![];
        for k in (1..t.len()).filter(|&k| t.kind[k] == IDENT && t.data[k] == self.words.macro_use) {
            // Up to the end of the attribute, and over others.
            let Some(mut p) = (k..t.len()).find(|&p| t.kind[p] == b']') else { continue };
            while t.kind.get(p + 1) == Some(&b'#') {
                p = t.data[p + 2] as usize;
            }
            let name = |k: usize| if t.kind.get(k) == Some(&IDENT) { self.names.get(t.data[k]) } else { "" };
            let p = p + 1 + (name(p + 1) == "pub") as usize;
            if name(p) == "extern" && name(p + 1) == "crate" {
                all.push(name(p + 2).to_string());
            }
        }
        all
    }
    /// From `#![recursion_limit = "256"]` in the root file.
    fn recursion_limit(&self, a: u32) -> Option<u32> {
        let t = &self.asts[a as usize].tokens;
        let k = (1..t.len()).find(|&k| t.kind[k] == IDENT && t.kind[k - 1] == b'[' && self.names.get(t.data[k]) == "recursion_limit")?;
        text_of(&self.text, t.start[k + 2]).trim_matches('"').parse().ok()
    }
    /// Whether a crate has an attribute like `#![no_main]`.
    pub fn has_attribute(&self, krate: usize, name: &str) -> bool {
        let ast = &self.asts[self.crates[krate].root as usize];
        let root = ast.nodes[ast.root as usize];
        let mut found = false;
        if root.kind == Kind::With {
            self.attributes(krate, ast, root.a, |k| found |= self.names.get(ast.tokens.data[k]) == name);
        }
        found
    }
    /// Nothing more is expanded after the first macro that has no end: it may double each time.
    fn too_deep(&mut self, depth: u32) -> bool {
        self.endless |= depth > self.depth_limit;
        self.endless
    }
    fn call(&mut self, a: u32, e: Event, mut place: Place) {
        let What::Call(how) = e.what else { return };
        let ast = &self.asts[a as usize];
        let n = ast.nodes[e.node as usize];
        let Some(id) = self.lookup(place.krate, place.module, a, n.a) else {
            if self.around.len() != self.scope.len() || self.around.last() != self.scope.last() {
                self.around = Rc::new(self.scope.clone());
            }
            self.later.push((a, e, place, self.around.clone()));
            return;
        };
        place.depth += 1;
        if self.too_deep(place.depth) {
            let name = self.names.get(ast_name(&self.asts[a as usize], n.b)).to_string();
            return self.error(a, n.tok, &format!("{name}!: macros nested too deeply"));
        }
        self.expansions += 1;
        let made = match &self.macros[id as usize] {
            m if m.builtin => self.builtin(id, a, n.b, how, &place),
            m if m.procedural.is_some() => self.expand_procedural(id, a, n.b, how, &place),
            _ => self.expand(id, a, n.b, how),
        };
        match made {
            Ok(None) => {}
            Ok(Some(b)) => {
                self.inside.insert((a, e.node), b);
                self.outside.insert(b, (a, e.node));
                let known = self.scope.len();
                if let Some(d) = self.included_from.take() {
                    place.here = d;
                }
                self.process(b, place);
                if matches!(how, As::Items | As::Statements) { self.adopt(b, a, e.end, known) } else { self.scope.truncate(known) }
            }
            Err(what) => {
                let name = self.names.get(ast_name(&self.asts[a as usize], n.b)).to_string();
                self.error(a, n.tok, &format!("in {name}!: {what}"));
            }
        }
    }
    fn expand(&mut self, id: u32, a: u32, open: u32, how: As) -> Result<Option<u32>, String> {
        let m = &self.macros[id as usize];
        let (def, krate, home) = (m.ast as usize, m.krate as usize, self.asts[m.ast as usize].tokens.from(m.open));
        let rules = match &m.rules {
            Some(r) => r.clone(),
            None => {
                let edition = self.crates[krate].unit.edition;
                let r = Rc::new(rules::compile(&self.asts[def].tokens, &self.names, m.open as usize, edition, m.inner)?);
                self.macros[id as usize].rules = Some(r.clone());
                r
            }
        };
        let args = &self.asts[a as usize].tokens;
        let mut range = open as usize + 1..args.data[open as usize] as usize;
        let plain;
        let args = if args.kind[range.clone()].contains(&DOC) {
            plain = rules::without_docs(args, range, self.words.doc);
            range = 0..plain.len() - 4;
            &plain
        } else {
            args
        };
        let from = self.asts.len() as u32;
        let call = Call { def: &self.asts[def].tokens, args, range, from, krate: self.crates[krate].itself, home };
        let t = rules::expand(&rules, &call, &mut self.names, &mut self.text, &mut self.mixed)?;
        let made = self.parse(t, how)?;
        if let Some(b) = made {
            self.made_by[b as usize] = id;
        }
        Ok(made)
    }
    /// The edition whose rules a token of a crate follows: that of the crate whose macro wrote it.
    pub fn edition_at(&self, krate: usize, a: u32, tok: u32) -> u32 {
        self.edition_of(krate, &self.asts[a as usize].tokens, tok)
    }
    fn edition_of(&self, krate: usize, t: &Tokens, k: u32) -> u32 {
        let part = self.editions.partition_point(|e| e.0 <= t.start[k as usize]);
        if part > 0 && self.editions[part - 1].1 != 0 {
            return self.editions[part - 1].1;
        }
        let tree = match t.from(k) {
            0 => return self.crates[krate].unit.edition,
            m if m & rules::MIXED != 0 => self.mixed[(m ^ rules::MIXED) as usize].0,
            m => m,
        };
        let krate = match self.made_by[tree as usize] {
            id if id >= DERIVED => krate,
            id => self.macros[id as usize].krate as usize,
        };
        self.crates[krate].unit.edition
    }
    /// The macro that wrote a token with this mark, and the mark around that macro's definition.
    pub fn written_by(&self, mark: u32) -> Option<((u32, u32), u32)> {
        let (tree, under) = match mark {
            0 => return None,
            m if m & rules::MIXED != 0 => self.mixed[(m ^ rules::MIXED) as usize],
            m => (m, u32::MAX),
        };
        let id = self.made_by[tree as usize];
        if id >= DERIVED {
            return None;
        }
        let at = self.definition(id);
        Some((at, if under != u32::MAX { under } else { self.asts[at.0 as usize].tokens.from(at.1) }))
    }
    /// The tree and the opening bracket of a macro's definition.
    pub fn definition(&self, id: u32) -> (u32, u32) {
        let m = &self.macros[id as usize];
        (m.ast, m.open)
    }
    fn parse(&mut self, t: Tokens, how: As) -> Result<Option<u32>, String> {
        let show = std::env::var_os("FTL_SHOW").is_some().then(|| t.clone());
        match parse_tokens(t, how) {
            Ok(ast) => Ok(Some(self.add(ast, how))),
            Err(e) => Err(match show {
                Some(t) => format!("{} (as {how:?}): {}", e.what, self.show(&t)),
                None => e.what.into(),
            }),
        }
    }
    /// The tokens as text.
    pub fn show(&self, t: &Tokens) -> String {
        let mut s = String::new();
        for k in 0..t.len() {
            match t.kind[k] {
                EOF => {}
                IDENT | ftl_syntax::lex::LIFETIME => s.push_str(self.names.get(t.data[k])),
                TEXT | ftl_syntax::lex::NUMBER => s.push_str(text_of(&self.text, t.start[k])),
                DOC => s.push_str("/** */"),
                6 => s.push('\u{ab}'),
                8 => s.push('\u{2039}'),
                7 => s.push('\u{bb}'),
                c => s.push(c as char),
            }
            if k + 1 < t.len() && !t.joint(k) {
                s.push(' ');
            }
        }
        s
    }
    /// Tokens as in the source, on one line.
    pub fn written(&self, a: u32, range: std::ops::Range<usize>) -> String {
        self.source_tokens(&self.asts[a as usize].tokens, range)
    }
    /// Tokens as `stringify!` writes them.
    pub fn stringified(&self, a: u32, range: std::ops::Range<usize>) -> String {
        self.written_tokens(&self.asts[a as usize].tokens, range)
    }
    fn source_tokens(&self, t: &Tokens, range: std::ops::Range<usize>) -> String {
        let mut s = String::new();
        let (mut end, mut last) = (None, None);
        for k in range {
            let text = match t.kind[k] {
                IDENT => {
                    let (name, from) = (self.names.get(t.data[k]), t.start[k] as usize);
                    let raw = self.text.as_bytes().get(from..from + 2) == Some(b"r#") && !name.starts_with("r#");
                    if raw { format!("r#{name}") } else { name.to_string() }
                }
                c if c.is_ascii_punctuation() => (c as char).to_string(),
                LIFETIME => format!("'{}", self.names.get(t.data[k]).trim_start_matches('\'')),
                _ if t.start[k] as usize >= self.text.len() => continue,
                ftl_syntax::lex::DOC => format!("#{}[doc = {}]", if t.data[k] == 1 { "!" } else { "" }, procs::raw(procs::doc_of(&self.text, t.start[k]))),
                TEXT if procs::is_comment(&self.text, t.start[k]) => procs::raw(procs::doc_of(&self.text, t.start[k])),
                _ => rules::text_of(&self.text, t.start[k]).to_string(),
            };
            // A space where the source has one.
            // What stands for a comment is all in one place, written as `#[doc = ".."]`.
            let same = last == Some(t.start[k]);
            if if same { text == "=" || s.ends_with('=') } else { end.is_some_and(|e| e != t.start[k]) } {
                s.push(' ');
            }
            last = Some(t.start[k]);
            end = Some(t.start[k] + text.len() as u32);
            s += &text;
        }
        s
    }
    /// The text that an expression stands for, which may be a call of any macro.
    fn fixed_text(&mut self, krate: usize, a: u32, p: &mut usize, depth: u32) -> Option<String> {
        let t = &self.asts[a as usize].tokens;
        if t.kind[*p] == ftl_syntax::lex::GROUP {
            // What a macro got as `$e:expr`.
            let end = t.data[*p] as usize;
            *p += 1;
            let s = self.fixed_text(krate, a, p, depth);
            *p = end + 1;
            return s;
        }
        // `::core::concat!`
        while t.kind[*p] == b':' || t.kind[*p] == IDENT && t.kind[*p + 1] == b':' {
            *p += 1;
        }
        if t.kind[*p] == TEXT
            && let Some(c) = text_of(&self.text, t.start[*p]).strip_prefix('\'')
        {
            *p += 1;
            let c = c.trim_end_matches('\'');
            // `'\''` and `'"'`, as they are written in a string.
            return Some(if matches!(c, "\\" | "\"") { format!("\\{}", if c == "\"" { '"' } else { '\'' }) } else { c.into() });
        }
        if t.kind[*p] == ftl_syntax::lex::NUMBER {
            *p += 1;
            return Some(ftl_syntax::lex::plain_number(text_of(&self.text, t.start[*p - 1])));
        }
        if t.kind[*p] == IDENT && matches!(self.names.get(t.data[*p]), "true" | "false") && t.kind[*p + 1] != b'!' {
            *p += 1;
            return Some(self.names.get(t.data[*p - 1]).into());
        }
        if t.kind[*p] != IDENT || t.kind[*p + 1] != b'!' || depth > 60 {
            return self.constant(krate, t, p);
        }
        let (word, open) = (t.data[*p], *p + 2);
        let end = t.data[open] as usize;
        let name = self.names.get(word);
        let own = self.scope.iter().rev().find(|s| s.name == word).map(|s| s.id).or_else(|| self.crates[krate].macros.get(&word).copied());
        if let Some(id) = own.filter(|&id| !self.macros[id as usize].builtin) {
            let b = self.expand(id, a, open as u32, As::Expr).ok()??;
            *p = end + 1;
            return self.fixed_text(krate, b, &mut 0, depth + 1);
        }
        if name != "concat" {
            return self.constant(krate, t, p);
        }
        let mut s = String::new();
        *p = open + 1;
        while *p < end {
            s += &self.fixed_text(krate, a, p, depth + 1)?;
            *p += 1;
        }
        *p = end + 1;
        Some(s)
    }
    /// The library of `#[link(name = "..", kind = "..")]`, unless its `cfg(..)` does not hold.
    fn linked(&self, krate: usize, t: &Tokens, open: usize) -> Option<String> {
        let mut name = None;
        let mut p = open + 1;
        while p < t.data[open] as usize {
            if t.kind[p + 1] == b'(' {
                if t.data[p] == self.words.cfg && !self.holds(krate, t, &mut (p + 2)) {
                    return None;
                }
                p = t.data[p + 1] as usize + 2;
                continue;
            }
            if self.names.get(t.data[p]) == "name" {
                name = self.string(t, p + 2).filter(|n| !n.is_empty()).map(Into::into);
            }
            p += 4;
        }
        name
    }
    /// The value of an argument made of string literals, `concat!` and `env!`.
    pub fn constant(&self, krate: usize, t: &Tokens, p: &mut usize) -> Option<String> {
        if t.kind[*p] == ftl_syntax::lex::GROUP {
            let end = t.data[*p] as usize;
            *p += 1;
            let s = self.constant(krate, t, p);
            *p = end + 1;
            return s;
        }
        if t.kind[*p] == TEXT {
            *p += 1;
            return self.string(t, *p - 1).map(Into::into);
        }
        let name = self.names.get(t.data[*p]);
        while t.kind[*p] != b'(' {
            *p += 1;
            if t.kind[*p] == EOF {
                return None;
            }
        }
        let end = t.data[*p] as usize;
        let mut s = String::new();
        *p += 1;
        if name == "stringify" {
            let from = std::mem::replace(p, end + 1);
            return Some(self.written_tokens(t, from..end));
        }
        while *p < end {
            s += &self.constant(krate, t, p)?;
            *p += 1;
        }
        *p = end + 1;
        match name {
            "concat" => Some(s),
            "env" => self.env(krate, &s),
            _ => None,
        }
    }
    /// The macro that the compiler has built in and `use` gives this other name in the crate.
    pub fn built_in_as(&self, krate: usize, name: u32) -> Option<u32> {
        let old = *self.crates[krate].renamed.get(&name)?;
        self.crates.iter().any(|c| c.macros.get(&old).is_some_and(|&m| self.macros[m as usize].builtin)).then_some(old)
    }
    /// Macros that the compiler implements. Those that make a value stay calls; if their arguments
    /// are expressions, these are read here.
    fn builtin(&mut self, _: u32, a: u32, open: u32, how: As, place: &Place) -> Result<Option<u32>, String> {
        let t = &self.asts[a as usize].tokens;
        let range = open as usize + 1..t.data[open as usize] as usize;
        let name = t.data[open as usize - 2];
        let name = self.names.get(self.built_in_as(place.krate, name).unwrap_or(name));
        match name {
            "format_args" | "format_args_nl" | "const_format_args" | "assert" | "panic" | "unreachable" | "concat" | "type_ascribe" => {
                let mut out = Out::default();
                out.copy(t, range, None);
                out.t.end(u32::MAX);
                self.parse(out.t, As::Exprs)
            }
            "global_asm" => {
                if self.asm(place.krate, t, range.clone()).is_none_or(|x| x.operands.is_empty() && !x.lines.iter().any(|l| matches!(l, asm::Line::Expr(_)))) {
                    self.global_asm.push((place.krate, a, open));
                    return Ok(None);
                }
                // Its operands are those of a function that is only assembly.
                let name = format!("{GLOBAL_ASM}{a}_{open}");
                let text = format!("#[unsafe(naked)] #[unsafe(export_name = \"{name}\")] extern \"C\" fn {name}() {{ __core::arch::naked_asm!(__s0) }}");
                let mut out = Out::default();
                self.write(a, &text, &[range], &mut out)?;
                out.t.end(u32::MAX);
                self.parse(out.t, how)
            }
            "asm" | "naked_asm" => match self.asm_exprs(place.krate, t, range) {
                Some(t) => self.parse(t, As::Exprs),
                None => Ok(None),
            },
            "compile_error" => {
                let s = self.constant(place.krate, t, &mut (open as usize + 1)).unwrap_or_default();
                Err(String::from_utf8(ftl_syntax::lex::unescape(&format!("\"{s}\""))).unwrap_or(s))
            }
            "include" => {
                let path = self.fixed_text(place.krate, a, &mut (open as usize + 1), 0).ok_or("this path is not a constant")?;
                let path = unescaped(path);
                let path = place.here.join(path);
                self.included_from = path.parent().map(Into::into);
                let a = self.file(&path, how, place.krate)?;
                self.from_files.insert(a);
                Ok(Some(a))
            }
            "include_str" | "include_bytes" => {
                // Also where nothing uses it: macros name the files that they read in this way.
                if let Some(path) = self.fixed_text(place.krate, a, &mut (open as usize + 1), 0) {
                    let path = place.here.join(unescaped(path));
                    self.read.borrow_mut().insert((place.krate, path));
                }
                Ok(None)
            }
            "cfg_select" => {
                let mut p = range.start;
                // The whole may have braces of its own.
                if t.kind[p] == b'{' && t.data[p] as usize + 1 == range.end {
                    p += 1;
                }
                while p < range.end && matches!(t.kind[p], IDENT | ftl_syntax::lex::GROUP) {
                    let yes = t.data[p] == ftl_syntax::lex::kw::underscore_ || self.holds(place.krate, t, &mut p);
                    while t.kind[p] != b'=' || t.kind[p + 1] != b'>' {
                        p += 1;
                        if p >= range.end {
                            return Err("expected `=>`".into());
                        }
                    }
                    p += 2;
                    let block = t.kind[p] == b'{';
                    let end = match block {
                        true => t.data[p] as usize,
                        false => ftl_syntax::Fragments::new(t).end(ftl_syntax::Fragment::Expr, p).ok_or("expected an expression")?,
                    };
                    if yes {
                        let mut out = Out::default();
                        // As an expression a block stays a block.
                        let keep = block && how == As::Expr;
                        let inner = p + (block && !keep) as usize;
                        out.copy(t, inner..end + keep as usize, None);
                        out.t.end(u32::MAX);
                        return self.parse(out.t, how);
                    }
                    p = end + block as usize;
                    while t.kind[p] == b',' {
                        p += 1;
                    }
                }
                Err("no condition holds".into())
            }
            _ => Ok(None),
        }
    }
}

/// A variable from outside of cargo. What cargo set for the program is not for all of its crates.
fn outside(name: &str) -> Option<String> {
    let known = std::env::var("FTLR_OUTER").ok();
    if name != "CARGO" && known.is_some_and(|k| !k.split(',').any(|k| k == name)) {
        return None;
    }
    std::env::var(name).ok()
}

/// What a text means that is given as it is written.
fn unescaped(s: String) -> String {
    if !s.contains('\\') {
        return s;
    }
    String::from_utf8(ftl_syntax::lex::unescape(&format!("\"{s}\""))).unwrap_or(s)
}

/// Part of a node's number in a place: what counts is its own token, such as the `[` of `x[k]`, and
/// not where the first operand starts.
pub const BY_TOKEN: u32 = 1 << 31;

impl Session {
    /// What takes how much memory, for `FTL_PROGRESS`.
    pub fn weights(&self) -> Vec<(&'static str, usize)> {
        use ftl_alloc::{of_map, of_vec};
        let tokens = |a: &Ast| of_vec(&a.tokens.kind) + of_vec(&a.tokens.start) + of_vec(&a.tokens.data) + of_vec(&a.tokens.from);
        vec![
            ("text", self.text.capacity()),
            ("tokens", self.asts.iter().map(tokens).sum()),
            ("nodes", self.asts.iter().map(|a| of_vec(&a.nodes)).sum()),
            ("lists of nodes", self.asts.iter().map(|a| of_vec(&a.extra) + of_vec(&a.events)).sum()),
            ("trees of syntax", of_vec(&self.asts)),
            ("expansions", of_map(&self.inside) + of_map(&self.outside) + of_vec(&self.mixed) + of_vec(&self.made_by)),
            ("macros", of_vec(&self.macros) + of_vec(&self.scope)),
        ]
    }
}
