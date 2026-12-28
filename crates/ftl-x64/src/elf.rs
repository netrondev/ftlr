use crate::unwind::{Link, Tables};
use crate::{Code, RelocKind, Target, compile_function};
use ftl_ir::{Data, Def, Linkage, Module, Sym};
use object::write::{Object, Relocation, SectionId, StandardSection, Symbol, SymbolId, SymbolSection};
use object::{Architecture, BinaryFormat, Endianness, RelocationFlags, SectionFlags, SectionKind, SymbolFlags, SymbolKind, SymbolScope, elf};
use std::collections::{HashMap, VecDeque};

struct Writer<'m> {
    m: &'m Module,
    obj: Object<'static>,
    /// Imports get a symbol when something first refers to them.
    ids: Vec<Option<SymbolId>>,
    libs: HashMap<&'static str, SymbolId>,
    sections: HashMap<String, SectionId>,
    whole: bool,
    names: &'m Names,
}

/// Names of functions for people, as in backtraces, which many may share.
#[derive(Clone, Default)]
pub struct Names {
    pub all: Vec<String>,
    /// Which of them a symbol has, if any.
    pub of: Vec<u32>,
}

/// Compiles every function of the module and returns an ELF relocatable object, in which each has
/// a section of its own, for the linker to leave out those that nothing needs.
pub fn write_object(m: &Module) -> Result<Vec<u8>, String> {
    write_all(m, &[], &Names::default(), false)?.write().map_err(|e| e.to_string())
}
/// The same for a whole program, all of which is needed. Some functions may have their code already,
/// by symbol.
pub fn write_program(m: &Module, ready: &[Option<Code>], names: &Names, to: impl std::io::Write) -> Result<(), String> {
    write_all(m, ready, names, true)?.write_stream(std::io::BufWriter::with_capacity(1 << 20, to)).map_err(|e| e.to_string())
}
/// With `whole`, everything is in the sections that are usual, and functions there call each other
/// without the help of the linker.
fn write_all(m: &Module, ready: &[Option<Code>], names: &Names, whole: bool) -> Result<Object<'static>, String> {
    let obj = Object::new(BinaryFormat::Elf, Architecture::X86_64, Endianness::Little);
    let mut w = Writer { m, obj, ids: vec![None; m.syms.len()], libs: HashMap::new(), sections: HashMap::new(), whole, names };
    let (mut tables, mut second) = (Tables::new(), None);
    let todo: Vec<usize> = (0..m.syms.len()).filter(|&k| m.syms[k].def.is_function() && !matches!(ready.get(k), Some(Some(_)))).collect();
    let threads = if todo.len() < FEW { 1 } else { ftl_ir::threads() };
    let (mut todo, mut made) = (&todo[..], VecDeque::new());
    // For `whole`: where each function is, and calls of functions that come later.
    let (mut places, mut later) = (vec![u32::MAX; if whole { m.syms.len() } else { 0 }], vec![]);
    for (k, s) in m.syms.iter().enumerate() {
        match &s.def {
            Def::None | Def::Same(_) => {}
            Def::Func(_) | Def::Packed(_) => {
                let new;
                let code = match ready.get(k) {
                    Some(Some(c)) => c,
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
                tables.add(k as u32, code, &mut second);
                let Code { bytes, relocs, .. } = code;
                let section = match &s.section {
                    Some(n) => w.section(n, SectionKind::Text),
                    None => w.standard(StandardSection::Text, &s.name),
                };
                let id = w.id(Sym(k as u32));
                let at = w.obj.add_symbol_data(id, section, bytes, 16);
                if whole && s.section.is_none() {
                    places[k] = u32::try_from(at).map_err(|_| "the program is too large")?;
                }
                for r in relocs {
                    if whole
                        && s.section.is_none()
                        && matches!(r.kind, RelocKind::Call | RelocKind::Pc32)
                        && let Target::Sym(to) = r.target
                        && let to = m.real(to)
                        && m.syms[to.idx()].def.is_function()
                        && m.syms[to.idx()].section.is_none()
                        && m.syms[to.idx()].linkage != Linkage::Weak
                    {
                        later.push((at as u32 + r.at, to));
                        continue;
                    }
                    let symbol = match r.target {
                        Target::Sym(s) => w.id(s),
                        Target::Lib(n) => w.lib(n),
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
                    w.reloc(section, at + r.at as u64, symbol, r_type, -4)?;
                }
            }
            Def::Data(d) => w.data(Sym(k as u32), d)?,
        }
    }
    if !later.is_empty() {
        let text = w.obj.section_id(StandardSection::Text);
        let bytes = w.obj.section_mut(text).data_mut();
        for (at, to) in later {
            // From the end of these four bytes.
            let far = places[to.idx()].wrapping_sub(at + 4);
            bytes[at as usize..][..4].copy_from_slice(&far.to_le_bytes());
        }
    }
    w.unwinding(tables)?;
    w.obj.add_section(vec![], b".note.GNU-stack".to_vec(), SectionKind::Other);
    Ok(w.obj)
}

/// So few functions are done before threads for them would have started.
const FEW: usize = 500;
/// How many functions have their code in memory before it is written.
const AT_ONCE: usize = 20_000;

/// The code of these functions, in their order.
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
                Link::Personality => (self.id(self.m.personality.ok_or("nothing says how panics unwind")?), 0),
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
    fn id(&mut self, s: Sym) -> SymbolId {
        let s = self.m.real(s);
        if let Some(id) = self.ids[s.idx()] {
            return id;
        }
        let sym = &self.m.syms[s.idx()];
        let import = matches!(sym.linkage, Linkage::Import | Linkage::ImportWeak);
        assert!(import || !matches!(sym.def, Def::None), "{} is never defined", sym.name);
        let known = self.names.of.get(s.idx()).and_then(|&n| self.names.all.get(n as usize)).filter(|_| sym.linkage == Linkage::Local);
        let id = self.obj.add_symbol(Symbol {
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
        });
        self.ids[s.idx()] = Some(id);
        id
    }

    fn lib(&mut self, name: &'static str) -> SymbolId {
        if let Some(&id) = self.libs.get(name) {
            return id;
        }
        // The module may import or define the same function under its own symbol.
        let id = match self.m.syms.iter().position(|s| s.name == name) {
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

    fn data(&mut self, s: Sym, d: &Data) -> Result<(), String> {
        let sym = &self.m.syms[s.idx()];
        let zero = d.relocs.is_empty() && d.bytes.iter().all(|&b| b == 0);
        let kind = match (d.tls, d.writable) {
            (true, _) if zero => StandardSection::UninitializedTls,
            (true, _) => StandardSection::Tls,
            (_, true) if zero => StandardSection::UninitializedData,
            (_, true) => StandardSection::Data,
            _ if d.relocs.is_empty() => StandardSection::ReadOnlyData,
            _ => StandardSection::ReadOnlyDataWithRel,
        };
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
            self.obj.add_symbol_bss(id, section, d.bytes.len() as u64, d.align as u64);
            return Ok(());
        }
        let at = self.obj.add_symbol_data(id, section, &d.bytes, d.align as u64);
        for r in &d.relocs {
            let symbol = self.id(r.sym);
            self.reloc(section, at + r.at, symbol, elf::R_X86_64_64, r.addend)?;
        }
        Ok(())
    }
}
