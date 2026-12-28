use crate::unwind::{Link, Tables};
use crate::{Code, RelocKind, Target, compile_function};
use ftl_ir::{Data, Def, Linkage, Module, Sym};
use object::write::{Object, Relocation, SectionId, StandardSection, Symbol, SymbolId, SymbolSection};
use object::{Architecture, BinaryFormat, Endianness, RelocationFlags, SectionFlags, SectionKind, SymbolFlags, SymbolKind, SymbolScope, elf};
use std::collections::{HashMap, VecDeque};

/// The sections of an object that others can refer to by their start, by number.
const SECTIONS: [StandardSection; 5] =
    [StandardSection::Text, StandardSection::Data, StandardSection::UninitializedData, StandardSection::ReadOnlyData, StandardSection::ReadOnlyDataWithRel];
/// Variables of threads have to be symbols of their own.
const TLS: u8 = 5;

/// Where something is in the object of an earlier build.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Place {
    /// Its number in `Parts::objects`, from 1; 0 for what is in none.
    object: u16,
    section: u8,
    at: u32,
}

impl Place {
    pub fn is_known(self) -> bool {
        self.object != 0
    }
}

/// What is known of a program that has some of its functions from earlier builds.
#[derive(Clone, Default)]
pub struct Parts {
    /// The code of the functions that have it already, by symbol.
    pub code: Vec<Option<Box<Code>>>,
    /// Where symbols are that other objects have. These are linked, too.
    pub places: Vec<Place>,
    /// The names of these objects.
    pub objects: Vec<String>,
}

/// An object with some of the symbols of a program.
pub struct Wanted<'a> {
    pub parts: &'a Parts,
    /// The symbols in their order.
    pub syms: &'a [u32],
    /// A name if later builds link this object, too. What `is_apart` has to be elsewhere then.
    pub name: Option<&'a str>,
}

/// Whether each build has to write this itself: it may be part of a list of what the program has, or have a name
/// that another definition can take the next time.
pub fn is_apart(s: &ftl_ir::Symbol) -> bool {
    s.section.is_some() || matches!(s.linkage, Linkage::Export | Linkage::Weak)
}

struct Writer<'m> {
    m: &'m Module,
    obj: Object<'static>,
    /// The place of each symbol in `known` and one more. Imports get one when something first refers to them.
    ids: Vec<u32>,
    known: Vec<SymbolId>,
    libs: HashMap<&'static str, SymbolId>,
    sections: HashMap<String, SectionId>,
    whole: bool,
    names: &'m Names,
    wanted: Option<&'m Wanted<'m>>,
    /// The starts of sections in other objects.
    starts: HashMap<(u16, u8), SymbolId>,
}

/// Names of functions for people, as in backtraces, which many may share.
#[derive(Clone, Default)]
pub struct Names {
    pub all: Vec<String>,
    /// Which of them a symbol has, if any.
    pub of: HashMap<u32, u32>,
}

/// Compiles every function of the module and returns an ELF relocatable object, in which each has
/// a section of its own, for the linker to leave out those that nothing needs.
pub fn write_object(m: &Module) -> Result<Vec<u8>, String> {
    let all: Vec<u32> = (0..m.syms.len() as u32).collect();
    write_all(m, &[], &all, &Names::default(), None)?.write().map_err(|e| e.to_string())
}
/// The same for a whole program, all of which is needed. Some functions may have their code already.
pub fn write_program(m: &Module, wanted: &Wanted, names: &Names, to: impl std::io::Write) -> Result<(), String> {
    write_all(m, &wanted.parts.code, wanted.syms, names, Some(wanted))?.write_stream(std::io::BufWriter::with_capacity(1 << 20, to)).map_err(|e| e.to_string())
}
/// Where these symbols will be in an object that is the next one in `Parts::objects`. The functions have their code.
pub fn places(m: &Module, parts: &Parts, syms: &[u32]) -> Result<Vec<(u32, Place)>, String> {
    let object = u16::try_from(parts.objects.len() + 1).map_err(|_| "there are too many objects")?;
    let mut ends = [0u64; SECTIONS.len()];
    let mut out = Vec::with_capacity(syms.len());
    for &k in syms {
        let s = &m.syms[k as usize];
        let (section, size, align) = match &s.def {
            Def::None | Def::Same(_) => continue,
            Def::Func(_) | Def::Packed(_) => (0, parts.code[k as usize].as_ref().ok_or("a function without code")?.bytes.len() as u64, 16),
            Def::Data(d) => match SECTIONS.iter().position(|&s| s == section_of(d)) {
                Some(n) => (n, d.bytes.len() as u64, d.align as u64),
                None => {
                    out.push((k, Place { object, section: TLS, at: 0 }));
                    continue;
                }
            },
        };
        let at = ends[section].next_multiple_of(align);
        ends[section] = at + size;
        out.push((k, Place { object, section: section as u8, at: u32::try_from(at).map_err(|_| "the program is too large")? }));
    }
    Ok(out)
}
fn section_of(d: &Data) -> StandardSection {
    let zero = d.relocs.is_empty() && d.bytes.iter().all(|&b| b == 0);
    match (d.tls, d.writable) {
        (true, _) if zero => StandardSection::UninitializedTls,
        (true, _) => StandardSection::Tls,
        (_, true) if zero => StandardSection::UninitializedData,
        (_, true) => StandardSection::Data,
        _ if d.relocs.is_empty() => StandardSection::ReadOnlyData,
        _ => StandardSection::ReadOnlyDataWithRel,
    }
}

/// Of a whole program, everything is in the sections that are usual, and functions there call each other
/// without the help of the linker.
fn write_all(m: &Module, ready: &[Option<Box<Code>>], syms: &[u32], names: &Names, wanted: Option<&Wanted>) -> Result<Object<'static>, String> {
    let whole = wanted.is_some();
    let obj = Object::new(BinaryFormat::Elf, Architecture::X86_64, Endianness::Little);
    let mut w = Writer {
        m,
        obj,
        ids: vec![0; m.syms.len()],
        known: vec![],
        libs: HashMap::new(),
        sections: HashMap::new(),
        whole,
        names,
        wanted,
        starts: HashMap::new(),
    };
    if let Some(name) = wanted.and_then(|w| w.name) {
        for (k, s) in SECTIONS.into_iter().enumerate() {
            let section = w.obj.section_id(s);
            w.obj.add_symbol(Symbol { section: SymbolSection::Section(section), ..outside(start_of(name, k as u8), SymbolKind::Data, false) });
        }
    }
    // What is said about these to others has to be right.
    let known = wanted.filter(|w| w.name.is_some()).map(|w| self::places(m, w.parts, syms)).transpose()?.unwrap_or_default();
    let mut known = known.into_iter();
    let mut check = |k: u32, at: u64| match known.next() {
        Some((of, p)) if of != k || p.section != TLS && p.at as u64 != at => Err(format!("{} is at {at} and not at {p:?}", m.syms[k as usize].name)),
        _ => Ok(()),
    };
    let (mut tables, mut second) = (Tables::new(), None);
    let is_function = |k: u32| m.syms[k as usize].def.is_function();
    let todo: Vec<usize> = syms.iter().filter(|&&k| is_function(k) && !matches!(ready.get(k as usize), Some(Some(_)))).map(|&k| k as usize).collect();
    let threads = if todo.len() < FEW { 1 } else { ftl_ir::threads() };
    let (mut todo, mut made) = (&todo[..], VecDeque::new());
    // For `whole`: where each function is and one more, and calls of functions, which may come later.
    let (mut places, mut later) = (vec![0u32; if whole { m.syms.len() } else { 0 }], vec![]);
    let mut is_here = vec![0u8; if whole { m.syms.len() } else { 0 }];
    if whole {
        syms.iter().for_each(|&k| is_here[k as usize] = 1);
    }
    for &k in syms {
        let s = &m.syms[k as usize];
        match &s.def {
            Def::None | Def::Same(_) => {}
            Def::Func(_) | Def::Packed(_) => {
                let new;
                let code = match ready.get(k as usize) {
                    Some(Some(c)) => &**c,
                    _ => {
                        if made.is_empty() {
                            let some;
                            (some, todo) = todo.split_at(todo.len().min(AT_ONCE));
                            made = compiled(m, some, threads).into();
                        }
                        new = made.pop_front().unwrap();
                        &new
                    }
                };
                tables.add(k, code, &mut second);
                let Code { bytes, relocs, .. } = code;
                let section = match &s.section {
                    Some(n) => w.section(n, SectionKind::Text),
                    None => w.standard(StandardSection::Text, &s.name),
                };
                let id = w.id(Sym(k));
                let at = w.obj.add_symbol_data(id, section, bytes, 16);
                check(k, at)?;
                if whole && s.section.is_none() {
                    places[k as usize] = u32::try_from(at + 1).map_err(|_| "the program is too large")?;
                }
                for r in relocs {
                    if whole
                        && s.section.is_none()
                        && matches!(r.kind, RelocKind::Call | RelocKind::Pc32)
                        && let Target::Sym(to) = r.target
                        && let to = m.real(to)
                        && is_here[to.idx()] != 0
                        && is_function(to.0)
                        && m.syms[to.idx()].section.is_none()
                        && m.syms[to.idx()].linkage != Linkage::Weak
                    {
                        later.push((at as u32 + r.at, to));
                        continue;
                    }
                    let (symbol, addend) = match r.target {
                        Target::Sym(s) => w.target(s),
                        Target::Lib(n) => (w.lib(n), 0),
                    };
                    if r.kind == RelocKind::TlsGd {
                        w.obj.symbol_mut(symbol).kind = SymbolKind::Tls;
                    }
                    let r_type = match r.kind {
                        RelocKind::Call => elf::R_X86_64_PLT32,
                        RelocKind::Pc32 => elf::R_X86_64_PC32,
                        RelocKind::Got => elf::R_X86_64_REX_GOTPCRELX,
                        RelocKind::TlsGd => elf::R_X86_64_TLSGD,
                    };
                    w.reloc(section, at + r.at as u64, symbol, r_type, addend - 4)?;
                }
            }
            Def::Data(d) => {
                let at = w.data(Sym(k), d)?;
                check(k, at)?;
            }
        }
    }
    if !later.is_empty() {
        let text = w.obj.section_id(StandardSection::Text);
        let bytes = w.obj.section_mut(text).data_mut();
        for (at, to) in later {
            // From the end of these four bytes.
            let far = (places[to.idx()] - 1).wrapping_sub(at + 4);
            bytes[at as usize..][..4].copy_from_slice(&far.to_le_bytes());
        }
    }
    w.unwinding(tables)?;
    w.obj.add_section(vec![], b".note.GNU-stack".to_vec(), SectionKind::Other);
    Ok(w.obj)
}

/// A symbol that all objects of a program see, which is not here.
fn outside(name: String, kind: SymbolKind, weak: bool) -> Symbol {
    Symbol { name: name.into(), value: 0, size: 0, kind, scope: SymbolScope::Linkage, weak, section: SymbolSection::Undefined, flags: SymbolFlags::None }
}
fn start_of(object: &str, section: u8) -> String {
    format!("ftl.{section}.{object}")
}

/// So few functions are done before threads for them would have started.
const FEW: usize = 500;
/// How many functions have their code in memory before it is written.
const AT_ONCE: usize = 20_000;

/// The code of these functions, in their order.
pub fn compile_all(m: &Module, funcs: &[usize]) -> Vec<Code> {
    compiled(m, funcs, if funcs.len() < FEW { 1 } else { ftl_ir::threads() })
}
fn compiled(m: &Module, funcs: &[usize], threads: usize) -> Vec<Code> {
    let one = |k: usize| match &m.syms[k].def {
        Def::Packed(p) => compile_function(m, &p.unpack()),
        Def::Func(f) => compile_function(m, f),
        _ => unreachable!("only functions are compiled"),
    };
    ftl_ir::in_order(funcs.len(), &mut vec![(); threads], |_, k| one(funcs[k]))
}

impl Writer<'_> {
    fn unwinding(&mut self, t: Tables) -> Result<(), String> {
        if t.links.is_empty() {
            return Ok(());
        }
        let pads = self.section(".gcc_except_table", SectionKind::ReadOnlyData);
        self.obj.append_section_data(pads, &t.pads, 4);
        let pads = self.obj.section_symbol(pads);
        let frames = self.section(".eh_frame", SectionKind::ReadOnlyData);
        self.obj.append_section_data(frames, &t.frames, 8);
        for (at, l) in t.links {
            let (symbol, addend) = match l {
                Link::Personality => self.target(self.m.personality.ok_or("nothing says how panics unwind")?),
                Link::Function(k) => {
                    let id = self.id(Sym(k));
                    let symbol = self.obj.symbol(id);
                    match (symbol.section, symbol.value) {
                        // In a shared library, a name that others can use may stand for a function elsewhere.
                        (SymbolSection::Section(s), at) if self.m.syms[k as usize].linkage == Linkage::Export => (self.obj.section_symbol(s), at as i64),
                        _ => (id, 0),
                    }
                }
                Link::Pads(k) => (pads, k as i64),
            };
            self.reloc(frames, at, symbol, elf::R_X86_64_PC32, addend)?;
        }
        Ok(())
    }
    /// The symbol for something, and how far behind it that is.
    fn target(&mut self, s: Sym) -> (SymbolId, i64) {
        let s = self.m.real(s);
        let place = self.wanted.and_then(|w| w.parts.places.get(s.idx())).copied().unwrap_or_default();
        if !place.is_known() || self.ids[s.idx()] != 0 || place.section != TLS && self.m.syms[s.idx()].linkage != Linkage::Local {
            return (self.id(s), 0);
        }
        let object = &self.wanted.unwrap().parts.objects[place.object as usize - 1];
        if place.section == TLS {
            let id = self.obj.add_symbol(outside(format!("ftl.t{}.{object}", s.0), SymbolKind::Tls, false));
            self.know(s, id);
            return (id, 0);
        }
        let (obj, key) = (&mut self.obj, (place.object, place.section));
        let start = *self.starts.entry(key).or_insert_with(|| obj.add_symbol(outside(start_of(object, place.section), SymbolKind::Unknown, false)));
        (start, place.at as i64)
    }
    fn id(&mut self, s: Sym) -> SymbolId {
        let s = self.m.real(s);
        if let Some(k) = self.ids[s.idx()].checked_sub(1) {
            return self.known[k as usize];
        }
        let sym = &self.m.syms[s.idx()];
        let import = matches!(sym.linkage, Linkage::Import | Linkage::ImportWeak);
        assert!(import || !matches!(sym.def, Def::None), "{} is never defined", sym.name);
        let known = self.names.of.get(&s.0).and_then(|&n| self.names.all.get(n as usize)).filter(|_| sym.linkage == Linkage::Local);
        let mut new = Symbol {
            name: known.unwrap_or(&sym.name).as_bytes().to_vec(),
            value: 0,
            size: 0,
            kind: match &sym.def {
                Def::None | Def::Same(_) => SymbolKind::Unknown,
                Def::Func(_) | Def::Packed(_) => SymbolKind::Text,
                Def::Data(d) if d.tls => SymbolKind::Tls,
                Def::Data(_) => SymbolKind::Data,
            },
            scope: match sym.linkage {
                Linkage::Local => SymbolScope::Compilation,
                Linkage::Hidden => SymbolScope::Linkage,
                _ => SymbolScope::Dynamic,
            },
            weak: matches!(sym.linkage, Linkage::Weak | Linkage::ImportWeak),
            section: SymbolSection::Undefined,
            flags: SymbolFlags::None,
        };
        if let Some(w) = self.wanted
            && (w.name.is_some() || !w.parts.objects.is_empty())
        {
            // Without its crate nothing defines it any more, and nothing that runs refers to it.
            let weak = w.name.is_some() && is_apart(sym);
            new.weak |= weak;
            if sym.linkage == Linkage::Local && sym.section.is_some() {
                new = outside(format!("ftl.s{}", s.0), new.kind, weak);
            } else if let Some(name) = w.name
                && new.kind == SymbolKind::Tls
                && sym.linkage == Linkage::Local
            {
                new = outside(format!("ftl.t{}.{name}", s.0), new.kind, false);
            }
        }
        let id = self.obj.add_symbol(new);
        self.know(s, id);
        id
    }
    fn know(&mut self, s: Sym, id: SymbolId) {
        self.known.push(id);
        self.ids[s.idx()] = self.known.len() as u32;
    }

    fn lib(&mut self, name: &'static str) -> SymbolId {
        if let Some(&id) = self.libs.get(name) {
            return id;
        }
        // The module may import or define the same function under its own symbol. The linker finds that out, too, which
        // is less work with few new functions among very many.
        let few = self.wanted.is_some_and(|w| !w.parts.objects.is_empty());
        let own = if few { None } else { self.m.syms.iter().position(|s| s.linkage != Linkage::Local && s.name == name) };
        let id = match own {
            Some(k) => self.id(Sym(k as u32)),
            None => self.obj.add_symbol(Symbol {
                name: name.into(),
                value: 0,
                size: 0,
                kind: SymbolKind::Unknown,
                scope: SymbolScope::Dynamic,
                weak: false,
                section: SymbolSection::Undefined,
                flags: SymbolFlags::None,
            }),
        };
        self.libs.insert(name, id);
        id
    }

    /// The section for something: its own, unless the linker has nothing to leave out.
    fn standard(&mut self, kind: StandardSection, name: &str) -> SectionId {
        if self.whole { self.obj.section_id(kind) } else { self.obj.add_subsection(kind, name.as_bytes()) }
    }
    fn section(&mut self, name: &str, kind: SectionKind) -> SectionId {
        let obj = &mut self.obj;
        *self.sections.entry(name.into()).or_insert_with(|| obj.add_section(vec![], name.into(), kind))
    }

    fn reloc(&mut self, s: SectionId, offset: u64, symbol: SymbolId, r_type: u32, addend: i64) -> Result<(), String> {
        let flags = RelocationFlags::Elf { r_type };
        self.obj.add_relocation(s, Relocation { offset, symbol, addend, flags }).map_err(|e| e.to_string())
    }

    fn data(&mut self, s: Sym, d: &Data) -> Result<u64, String> {
        let sym = &self.m.syms[s.idx()];
        let kind = section_of(d);
        let id = self.id(s);
        let section = match &sym.section {
            Some(n) => {
                let w = d.writable || !d.relocs.is_empty();
                let kind = match n.split('.').nth(1) {
                    Some("init_array") => SectionKind::Elf(elf::SHT_INIT_ARRAY),
                    Some("fini_array") => SectionKind::Elf(elf::SHT_FINI_ARRAY),
                    _ if w => SectionKind::Data,
                    _ => SectionKind::ReadOnlyData,
                };
                let id = self.section(n, kind);
                if let SectionKind::Elf(_) = kind {
                    self.obj.section_mut(id).flags = SectionFlags::Elf { sh_flags: (elf::SHF_ALLOC | elf::SHF_WRITE) as u64 };
                }
                id
            }
            None => self.standard(kind, &sym.name),
        };
        if sym.section.is_none() && matches!(kind, StandardSection::UninitializedTls | StandardSection::UninitializedData) {
            return Ok(self.obj.add_symbol_bss(id, section, d.bytes.len() as u64, d.align as u64));
        }
        let at = self.obj.add_symbol_data(id, section, &d.bytes, d.align as u64);
        for r in &d.relocs {
            let (symbol, more) = self.target(r.sym);
            self.reloc(section, at + r.at, symbol, elf::R_X86_64_64, r.addend + more)?;
        }
        Ok(at)
    }
}
