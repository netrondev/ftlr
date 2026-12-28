//! `asm!`, `naked_asm!` and `global_asm!`.
//!
//! Single instructions that work with fixed registers, like `syscall`, are written into the code.
//! Everything else becomes a function of its own in assembly, which the system's assembler
//! translates: it gets a pointer to memory that has a slot for each operand, loads the registers from
//! there, and stores the results there.

use std::fmt::Write;
use std::rc::Rc;

use ftl_expand::asm::{Line, Role};
use ftl_ir::{Callee, Linkage, Sym, Ty as I, Value as V};
use ftl_syntax::Kind as K;
use ftl_types::tree::{Asm, AsmOperand, E, Id};
use ftl_types::ty::*;

use crate::body::{F, Val};
use crate::{Item, Low};

/// Assembly for the program.
#[derive(Clone, Default)]
pub struct Piece {
    pub text: String,
    /// What it refers to.
    pub syms: Vec<Sym>,
}

/// Bytes for each operand: enough for the widest register.
const SLOT: u64 = 64;

/// The registers by their numbers in machine code.
const GENERAL: [[&str; 4]; 16] = [
    ["rax", "eax", "ax", "al"],
    ["rcx", "ecx", "cx", "cl"],
    ["rdx", "edx", "dx", "dl"],
    ["rbx", "ebx", "bx", "bl"],
    ["rsp", "esp", "sp", "spl"],
    ["rbp", "ebp", "bp", "bpl"],
    ["rsi", "esi", "si", "sil"],
    ["rdi", "edi", "di", "dil"],
    ["r8", "r8d", "r8w", "r8b"],
    ["r9", "r9d", "r9w", "r9b"],
    ["r10", "r10d", "r10w", "r10b"],
    ["r11", "r11d", "r11w", "r11b"],
    ["r12", "r12d", "r12w", "r12b"],
    ["r13", "r13d", "r13w", "r13b"],
    ["r14", "r14d", "r14w", "r14b"],
    ["r15", "r15d", "r15w", "r15b"],
];
/// Those that `reg` may be, first the ones that few instructions want.
const ANY: [u8; 14] = [8, 9, 10, 11, 6, 7, 1, 2, 0, 12, 13, 14, 15, 3];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Reg {
    General(u8),
    /// The number, and how many bytes the operand has.
    Vector(u8, u8),
    Mask(u8),
    /// Only ever named to say that it is overwritten.
    Other,
}

impl Reg {
    fn named(name: &str) -> Option<Reg> {
        let high = ["ah", "ch", "dh", "bh"].iter().position(|n| *n == name);
        if let Some(k) = high.or_else(|| GENERAL.iter().position(|r| r.contains(&name))) {
            return Some(Reg::General(k as u8));
        }
        let number = |p: &str| name.strip_prefix(p).and_then(|n| n.parse::<u8>().ok()).filter(|n| *n < 32);
        for (p, size) in [("xmm", 16), ("ymm", 32), ("zmm", 64)] {
            if let Some(n) = number(p) {
                return Some(Reg::Vector(n, size));
            }
        }
        if let Some(n) = number("k") {
            return Some(Reg::Mask(n));
        }
        (name.starts_with("st") || name.starts_with("mm") || name.starts_with("tmm")).then_some(Reg::Other)
    }
    /// Whether both are parts of one register.
    fn is_same(self, other: Reg) -> bool {
        match (self, other) {
            (Reg::Vector(a, _), Reg::Vector(b, _)) => a == b,
            (Reg::Other, _) => false,
            (a, b) => a == b,
        }
    }
    fn written(self, how: Option<char>, byte: bool) -> Option<String> {
        Some(match self {
            Reg::General(k) => {
                let r = GENERAL[k as usize];
                match how {
                    None if byte => r[3],
                    None | Some('r') => r[0],
                    Some('e') => r[1],
                    Some('x') => r[2],
                    Some('l') => r[3],
                    Some('h') => return (k < 4).then(|| ["ah", "ch", "dh", "bh"][k as usize].to_string()),
                    _ => return None,
                }
                .to_string()
            }
            Reg::Vector(k, size) => match how {
                Some(c @ ('x'..='z')) => format!("{c}mm{k}"),
                None => format!(
                    "{}mm{k}",
                    if size == 16 {
                        'x'
                    } else if size == 32 {
                        'y'
                    } else {
                        'z'
                    }
                ),
                _ => return None,
            },
            Reg::Mask(k) => format!("k{k}"),
            Reg::Other => return None,
        })
    }
    /// The instruction that moves it from or to a slot.
    fn moved(self, base: &str, slot: usize, load: bool) -> String {
        let at = format!("[{base} + {}]", slot as u64 * SLOT);
        let (code, r) = match self {
            Reg::General(k) => ("mov", GENERAL[k as usize][0].to_string()),
            Reg::Vector(_, size) => (if size == 16 { "movups" } else { "vmovups" }, self.written(None, false).unwrap()),
            Reg::Mask(k) => ("kmovq", format!("k{k}")),
            Reg::Other => return String::new(),
        };
        if load { format!("    {code} {r}, {at}\n") } else { format!("    {code} {at}, {r}\n") }
    }
}

/// Machine code of instructions which are often alone.
fn known(text: &str) -> Option<&'static [u8]> {
    Some(match text {
        "syscall" => &[0x0f, 0x05],
        "rdtsc" => &[0x0f, 0x31],
        "rdtscp" => &[0x0f, 0x01, 0xf9],
        "xgetbv" => &[0x0f, 0x01, 0xd0],
        "pause" => &[0xf3, 0x90],
        "nop" => &[0x90],
        "int3" => &[0xcc],
        "int 0x29" => &[0xcd, 0x29],
        "ud2" => &[0x0f, 0x0b],
        "mfence" => &[0x0f, 0xae, 0xf0],
        "lfence" => &[0x0f, 0xae, 0xe8],
        "sfence" => &[0x0f, 0xae, 0xf8],
        _ => return None,
    })
}

/// How the text of an operand is asked for: `{name:e}`.
enum Part<'a> {
    Text(&'a str),
    Operand(&'a str, Option<char>),
}

fn parts(text: &str) -> Option<Vec<Part<'_>>> {
    let (mut out, mut rest) = (vec![], text);
    while let Some(k) = rest.find(['{', '}']) {
        out.push(Part::Text(&rest[..k]));
        if rest[k..].starts_with("{{") || rest[k..].starts_with("}}") {
            out.push(Part::Text(&rest[k..k + 1]));
            rest = &rest[k + 2..];
            continue;
        }
        let end = k + rest[k..].find('}').filter(|&e| e > 0)?;
        let (name, how) = rest[k + 1..end].split_once(':').unwrap_or((&rest[k + 1..end], ""));
        out.push(Part::Operand(name.trim(), how.chars().next()));
        rest = &rest[end + 1..];
    }
    out.push(Part::Text(rest));
    Some(out)
}

/// What the assembler gets.
fn whole(text: String) -> String {
    if text.is_empty() { text } else { format!(".intel_syntax noprefix\n.text\n{text}.section .note.GNU-stack,\"\",@progbits\n") }
}

impl Low<'_> {
    /// A name for a symbol that assembly in another object can use.
    fn name_for_asm(&mut self, s: Sym) -> String {
        let x = &mut self.m.syms[s.idx()];
        if x.linkage == Linkage::Local {
            x.name = format!("__ftlr_{}_{}", s.idx(), x.name.replace(|c: char| !c.is_ascii_alphanumeric(), "_"));
            x.linkage = Linkage::Hidden;
        }
        // `exit@GLIBC_2.2.5`
        if x.name.contains('@') {
            return format!("\"{}\"", x.name);
        }
        x.name.clone()
    }
    pub fn is_naked(&self, d: u32) -> bool {
        self.c.r.defs[d as usize].kind == K::Fn && self.flags(d) & crate::inplace::flag::NAKED != 0
    }
    /// The symbol of a function with `#[naked]`.
    pub fn naked(&mut self, d: u32, l: List) -> Sym {
        if let Some(rules) = self.c.other_rules(d) {
            let what = format!("a function with the rules of `{rules}`");
            self.problem(&what);
        }
        let name = self.fixed_name(d).unwrap_or_else(|| format!("__ftlr_naked_{d}_{}", self.items.len()));
        let s = self.sym(Item::Foreign(name));
        self.syms.insert(Item::Fn(d, l), s);
        // One with this name in an earlier build was another one.
        self.stayed.leave(s);
        self.stayed.asm.remove(&s);
        self.naked.insert(s, (d, l));
        s
    }
    /// Writes the assembly behind a symbol if there is some, and gives what that refers to.
    pub fn assemble(&mut self, s: Sym) -> Vec<Sym> {
        if let Some((d, l)) = self.naked.remove(&s) {
            self.in_naked = Some(Piece::default());
            self.function(&Item::Fn(d, l));
            let piece = self.in_naked.take().unwrap();
            let name = self.m.syms[s.idx()].name.clone();
            let text = if name.starts_with(ftl_expand::GLOBAL_ASM) {
                // It may be in several sections.
                format!(".text\n.globl {name}\n.hidden {name}\n{name}:\n{}.text\n", piece.text)
            } else {
                format!(".globl {name}\n.type {name}, @function\n.p2align 4\n{name}:\n{}.size {name}, .-{name}\n", piece.text)
            };
            self.asm.insert(s, Piece { text, syms: piece.syms });
        }
        self.asm.get(&s).map_or(vec![], |p| p.syms.clone())
    }
    /// The assembly behind these symbols.
    pub fn assembly(&self, wanted: impl Fn(Sym) -> bool) -> String {
        let mut pieces: Vec<(Sym, &Piece)> = self.asm.iter().map(|(s, p)| (*s, p)).filter(|p| wanted(p.0)).collect();
        pieces.sort_by_key(|p| p.0.idx());
        whole(pieces.into_iter().map(|p| p.1.text.as_str()).collect())
    }
    /// What the crates of the program have outside of functions.
    pub fn global_assembly(&mut self) -> String {
        let mut out = String::new();
        for (krate, a, open) in self.c.r.s.global_asm.clone() {
            if self.is_gone(krate as u32) {
                continue;
            }
            let t = &self.c.r.ast(a).tokens;
            let range = open as usize + 1..t.data[open as usize] as usize;
            match self.c.r.s.asm(krate, t, range) {
                Some(asm) if asm.operands.is_empty() => {
                    let lines = asm.lines.iter().map(|l| match l {
                        Line::Written(s) => String::from_utf8_lossy(&ftl_types::format::unescape(s)).into_owned(),
                        Line::Text(s) => s.clone(),
                        Line::Expr(_) => String::new(),
                    });
                    let text = lines.collect::<Vec<_>>().join("\n");
                    let raw = asm.options.iter().any(|o| o == "raw");
                    let text = if raw { text } else { text.replace("{{", "{").replace("}}", "}") };
                    let att = asm.options.iter().any(|o| o == "att_syntax");
                    out += &format!(".text\n{}{text}\n.intel_syntax noprefix\n", if att { ".att_syntax prefix\n" } else { "" });
                }
                _ => self.problem("`global_asm!` with operands"),
            }
        }
        whole(out)
    }
}

impl F<'_, '_> {
    /// The number behind `const`, as text.
    fn number_of(&mut self, x: Id) -> Option<String> {
        let t = self.ty(x);
        let v = self.l.known_value(Item::Promoted(self.tree.number, x, self.args))?;
        Some(if v >> 127 != 0 && matches!(self.kind(t), Kind::Prim(3..=8)) { (v as i128).to_string() } else { v.to_string() })
    }
    /// The function or static behind `sym`.
    fn sym_of(&mut self, x: Id) -> Option<Sym> {
        if let E::Static(d) = self.tree.exprs[x as usize].e {
            return Some(self.l.sym(Item::Static(d)));
        }
        let t = self.ty(x);
        let Kind::FnDef(d, args) = self.kind(t) else { return None };
        self.l.pointer_sym(d, args)
    }
    pub fn asm(&mut self, asm: &Rc<Asm>, ops: &[AsmOperand]) {
        let has = |o: &str| asm.options.iter().any(|x| x == o);
        let text = asm.text.trim();
        let mut fixed: Vec<Option<String>> = vec![];
        let mut syms = vec![];
        for o in ops {
            fixed.push(match (o.role, o.input) {
                (Role::Value, _) => None,
                (Role::Const, Some(x)) => self.number_of(x),
                (_, x) => x.and_then(|x| self.sym_of(x)).map(|s| {
                    syms.push(s);
                    self.l.name_for_asm(s)
                }),
            });
            if o.role != Role::Value && fixed.last() == Some(&None) {
                self.problem("this operand of `asm!`");
                return self.trap();
            }
        }
        if asm.naked {
            let body = self.template(asm, ops, &fixed, &vec![Reg::Other; ops.len()]);
            match (body, self.l.in_naked.is_some()) {
                (Some(text), true) => self.l.in_naked = Some(Piece { text, syms }),
                _ => self.problem("this `naked_asm!`"),
            }
            return self.trap();
        }
        // First the values, then the places.
        let mut given = vec![];
        for o in ops {
            let value = o.role == Role::Value;
            let v = o.input.filter(|_| value).map(|x| (self.value(x), self.ty(x)));
            let to = o.output.filter(|_| value).map(|x| self.place(x));
            given.push((v, to));
        }
        // A lone comment only stops the optimizer from seeing through its operands.
        if text.is_empty() || text.starts_with("/*") && text.find("*/") == Some(text.len() - 2) || text.starts_with('#') && !text.contains('\n') {
            for (x, to) in given {
                if let (Some((v, t)), Some(p)) = (x, to) {
                    self.store_val(p.addr, v, t);
                }
            }
            return;
        }
        // The library asks what the processor can do.
        if text == "mov {0:r}, rbx\ncpuid\nxchg {0:r}, rbx"
            && let [(_, b), (Some((Val::One(ia), _)), a), (Some((Val::One(ic), _)), c), (_, d)] = &given[..]
        {
            // mov rsi, rbx; cpuid; xchg rsi, rbx
            let r = self.raw(&[0x48, 0x89, 0xde, 0x0f, 0xa2, 0x48, 0x87, 0xde], &[(0, *ia), (1, *ic)], &[0, 6, 1, 2]);
            for (v, p) in r.into_iter().zip([a, b, c, d]) {
                if let Some(p) = p {
                    let v = self.resize(v, I::I32, false);
                    self.store(p.addr, v);
                }
            }
            return;
        }
        let Some(regs) = registers(
            ops,
            &given.iter().map(|g| g.0.as_ref().map(|v| v.1).or(g.1.as_ref().map(|p| p.ty))).map(|t| t.map_or(0, |t| self.layout(t).size)).collect::<Vec<_>>(),
        ) else {
            self.problem("the registers of this `asm!`");
            return self.trap();
        };
        let simple = regs.iter().zip(&given).all(|(r, (x, to))| {
            let one = |t: Ty, s: &mut Self| matches!(s.layout(t).abi, crate::Abi::One(i) if !i.is_float() && !i.is_wide());
            (x.is_none() && to.is_none())
                || matches!(r, Reg::General(k) if !matches!(k, 3 | 4 | 5 | 12..=15))
                    && x.as_ref().is_none_or(|x| one(x.1, self))
                    && to.as_ref().is_none_or(|p| one(p.ty, self))
        });
        if simple && let Some(code) = known(text) {
            let number = |r: &Reg| if let Reg::General(k) = *r { k } else { unreachable!() };
            let ins: Vec<(u8, V)> =
                regs.iter().zip(&given).filter_map(|(r, g)| if let Some((Val::One(v), _)) = g.0 { Some((number(r), v)) } else { None }).collect();
            let places: Vec<_> = regs.iter().zip(&given).filter_map(|(r, g)| Some((number(r), g.1.clone()?))).collect();
            let outs: Vec<u8> = places.iter().map(|p| p.0).collect();
            let vals = self.raw(code, &ins, &outs);
            for (v, (_, p)) in vals.into_iter().zip(places) {
                let crate::Abi::One(i) = self.layout(p.ty).abi else { unreachable!() };
                let v = self.resize(v, i, false);
                self.store(p.addr, v);
            }
            if has("noreturn") {
                self.trap();
            }
            return;
        }
        let Some(body) = self.template(asm, ops, &fixed, &regs) else {
            self.problem("the template of this `asm!`");
            return self.trap();
        };
        let mut code = String::from("    push rbp\n    push rbx\n    push r12\n    push r13\n    push r14\n    push r15\n    push rdi\n");
        // The pointer itself is the last to go.
        let mut loads: Vec<(usize, Reg)> = regs.iter().copied().enumerate().filter(|(k, _)| given[*k].0.is_some()).collect();
        loads.sort_by_key(|r| r.1 == Reg::General(7));
        loads.iter().for_each(|(k, r)| code += &r.moved("rdi", *k, true));
        code += &body;
        if has("noreturn") {
            code += "    ud2\n";
        } else {
            code += "    push rax\n    mov rax, [rsp + 8]\n";
            let stores: Vec<(usize, Reg)> = regs.iter().copied().enumerate().filter(|(k, _)| given[*k].1.is_some()).collect();
            stores.iter().filter(|r| r.1 != Reg::General(0)).for_each(|(k, r)| code += &r.moved("rax", *k, false));
            code += "    pop rcx\n";
            stores.iter().filter(|r| r.1 == Reg::General(0)).for_each(|(k, _)| code += &Reg::General(1).moved("rax", *k, false));
            code += "    pop rdi\n    pop r15\n    pop r14\n    pop r13\n    pop r12\n    pop rbx\n    pop rbp\n    cld\n";
            if regs.iter().any(|r| matches!(r, Reg::Vector(_, 32 | 64))) {
                code += "    vzeroupper\n";
            }
            code += "    ret\n";
        }
        // The same text is there once.
        let mut hash = 0xcbf2_9ce4_8422_2325u64;
        for b in code.bytes() {
            hash = (hash ^ b as u64).wrapping_mul(0x100_0000_01b3);
        }
        let name = format!("__ftlr_asm_{hash:016x}");
        let s = self.l.sym(Item::Foreign(name.clone()));
        let text = format!(".type {name}, @function\n.globl {name}\n.hidden {name}\n.p2align 4\n{name}:\n{code}.size {name}, .-{name}\n");
        self.l.asm.insert(s, Piece { text, syms });
        let block = self.alloca((ops.len() as u64 * SLOT).max(8), 16);
        for (k, (x, _)) in given.iter().enumerate() {
            if let Some((v, t)) = x {
                let p = self.offset(block, k as u64 * SLOT);
                self.store_val(p, *v, *t);
            }
        }
        self.call_value(Callee::Sym(s), vec![(Val::One(block), USIZE)], UNIT, None, false);
        if has("noreturn") {
            return self.trap();
        }
        for (k, (_, to)) in given.into_iter().enumerate() {
            if let Some(to) = to {
                let p = self.offset(block, k as u64 * SLOT);
                let v = self.load_val(p, to.ty);
                self.store_val(to.addr, v, to.ty);
            }
        }
    }
    /// The template with its operands filled in.
    fn template(&mut self, asm: &Asm, ops: &[AsmOperand], fixed: &[Option<String>], regs: &[Reg]) -> Option<String> {
        let has = |o: &str| asm.options.iter().any(|x| x == o);
        let att = has("att_syntax");
        let mut out = String::from(if att { ".att_syntax prefix\n" } else { "" });
        if has("raw") {
            out += &asm.text;
        } else {
            let mut next = 0;
            for p in parts(&asm.text)? {
                let (name, how) = match p {
                    Part::Text(s) => {
                        out += s;
                        continue;
                    }
                    Part::Operand(name, how) => (name, how),
                };
                let k = if name.is_empty() {
                    next += 1;
                    next - 1
                } else if let Ok(k) = name.parse::<usize>() {
                    k
                } else {
                    ops.iter().position(|o| o.name.as_deref() == Some(name))?
                };
                match fixed.get(k)? {
                    Some(s) => out += s,
                    None => write!(out, "{}{}", if att { "%" } else { "" }, regs[k].written(how, &*ops[k].reg == "reg_byte")?).unwrap(),
                }
            }
        }
        out += if att { "\n.intel_syntax noprefix\n" } else { "\n" };
        Some(out)
    }
}

/// Chooses a register for each operand.
fn registers(ops: &[AsmOperand], sizes: &[u64]) -> Option<Vec<Reg>> {
    let mut regs: Vec<Option<Reg>> = vec![];
    for o in ops {
        regs.push(match o.role {
            Role::Value if o.reg.starts_with('"') => Some(Reg::named(o.reg.trim_matches('"'))?),
            Role::Value => None,
            _ => Some(Reg::Other),
        });
    }
    for k in 0..ops.len() {
        if regs[k].is_some() {
            continue;
        }
        let all: Vec<Reg> = match &*ops[k].reg {
            "reg" | "reg_byte" => ANY.iter().map(|&r| Reg::General(r)).collect(),
            "reg_abcd" => [1, 2, 0, 3].map(Reg::General).to_vec(),
            "reg_iw" => return None,
            "xmm_reg" => (0..16).map(|r| Reg::Vector(r, if sizes[k] > 16 { 32 } else { 16 })).collect(),
            "ymm_reg" => (0..16).map(|r| Reg::Vector(r, 32)).collect(),
            "zmm_reg" => (0..32).map(|r| Reg::Vector(r, 64)).collect(),
            "kreg" => (1..8).map(Reg::Mask).collect(),
            _ => return None,
        };
        let is_free = |r: &Reg, share: bool| {
            regs.iter().zip(ops).all(|(x, o)| x.is_none_or(|x| !x.is_same(*r)) || share && ops[k].late && o.input.is_some() && o.output.is_none())
        };
        let r = all.iter().find(|r| is_free(r, false)).or_else(|| all.iter().find(|r| is_free(r, true)))?;
        regs[k] = Some(*r);
    }
    regs.into_iter().collect()
}
