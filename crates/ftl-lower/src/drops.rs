//! What happens to values at the end of their lives.
//!
//! Each variable that has to be destroyed has a flag in memory which says whether it has a value.
//! If parts of it are moved out, those have flags of their own; the first time that such a part is
//! found, the function is made again with a flag for it. The optimizer turns most flags into
//! constants.

use ftl_ir::{Bin, Block, Callee, Cmp, Op, Ty as I, Value as V};
use ftl_syntax::Kind as K;
use ftl_types::tree::{By, P, Pid};
use ftl_types::ty::*;

use crate::Item;
use crate::body::{F, Flag, IN_BOX, Kept, Place, Step, Val, Var, in_variant};

impl F<'_, '_> {
    /// Notes something that has to be destroyed if it has a value.
    pub fn variable(&mut self, addr: V, t: Ty) -> Option<u32> {
        if !self.l.needs_drop(t) {
            return None;
        }
        let n = self.vars.len() as u32;
        let mut paths = vec![vec![]];
        paths.extend(self.partial.iter().filter(|p| p.0 == n).map(|p| p.1.clone()));
        let zero = self.f.push(Block(0), Op::Const(0), Some(I::I8));
        let flags = paths
            .into_iter()
            .map(|path| {
                let set = self.alloca(1, 1);
                self.f.push(Block(0), Op::Store { ptr: set, val: zero }, None);
                let mark = (!self.calm).then(|| {
                    let mark = self.alloca(1, 1);
                    self.known.share(mark);
                    self.f.push(Block(0), Op::Mark { ptr: mark, on: false }, None);
                    mark
                });
                Flag { path, set, mark }
            })
            .collect();
        let (base, off) = self.known.base_of(addr);
        let kept = if self.calm {
            Kept::At(addr, 0)
        } else if let Op::Alloca { .. } = self.f.inst(base).op {
            Kept::At(base, off)
        } else {
            Kept::In(self.keep_word(addr))
        };
        self.vars.push(Var { addr, ty: t, flags, kept, back: None });
        self.order.push(n);
        Some(n)
    }
    /// Puts a variable into a scope. Everything in the scopes inside of that is destroyed before it.
    pub fn own(&mut self, scope: usize, v: u32) {
        let place = |s: &Self, v: u32| s.order.iter().rposition(|&x| x == v).expect("every variable has a place");
        let at = place(self, v);
        self.order.remove(at);
        let inner = self.scopes[scope + 1..].iter().find_map(|s| s.first());
        let at = inner.map_or(self.order.len(), |&v| place(self, v));
        self.order.insert(at, v);
        self.scopes[scope].push(v);
    }
    /// Binds the names of a parameter, which are destroyed before it, but after the next parameters.
    pub fn bind_param(&mut self, scope: usize, p: Pid, place: Place) {
        let var = place.path.as_ref().map(|p| p.0);
        if let Some(v) = var {
            self.scopes[scope].retain(|&x| x != v);
            self.own(scope, v);
        }
        // A name for the whole parameter is the parameter.
        if let P::Bind(l, By::Value, None) = self.tree.pats[p as usize].p {
            self.locals.insert(l, (place, var));
        } else {
            self.bind_all(p, &place);
        }
    }
    pub fn new_local(&mut self, l: u32, addr: V, t: Ty, has_value: bool) {
        let var = self.variable(addr, t);
        if let Some(v) = var {
            if has_value {
                self.set_flags(v, &[], true);
            }
            let to = self.block;
            self.own(to, v);
        }
        self.locals.insert(l, (Place { addr, meta: None, ty: t, path: var.map(|v| (v, vec![])) }, var));
    }
    pub fn set_flags(&mut self, v: u32, path: &[Step], on: bool) {
        let all: Vec<(V, Option<V>)> = self.vars[v as usize].flags.iter().filter(|f| f.path.starts_with(path)).map(|f| (f.set, f.mark)).collect();
        if all.is_empty() {
            return;
        }
        let x = self.int(I::I8, on as u64);
        for (f, mark) in all {
            self.store(f, x);
            self.mark(mark, on);
        }
    }
    fn mark(&mut self, ptr: Option<V>, on: bool) {
        if let Some(ptr) = ptr
            && !self.is_dead()
        {
            self.f.push(self.at, Op::Mark { ptr, on }, None);
        }
    }
    /// Puts a word where the code for panics finds it.
    pub fn keep_word(&mut self, val: V) -> V {
        let ptr = self.alloca(8, 8);
        self.known.share(ptr);
        self.f.push(self.at, Op::AtomicStore { ptr, val, fence: false }, None);
        ptr
    }
    /// The value of a place now belongs to someone else.
    pub fn moved(&mut self, p: &Place) {
        let Some((v, path)) = &p.path else { return };
        if !self.l.needs_drop(p.ty) {
            return;
        }
        if !self.vars[*v as usize].flags.iter().any(|f| f.path == *path) {
            self.partial.insert((*v, path.clone()));
            self.again = true;
        }
        self.set_flags(*v, path, false);
    }
    /// Destroys what is in a place before something else goes there.
    pub fn drop_part(&mut self, p: &Place) {
        match &p.path {
            Some((v, path)) => self.drop_path(*v, path, p),
            None => self.destroy(p),
        }
    }
    fn drop_path(&mut self, v: u32, path: &[Step], p: &Place) {
        if self.is_dead() || !self.l.needs_drop(p.ty) {
            return;
        }
        let flags = &self.vars[v as usize].flags;
        let nearest = flags.iter().filter(|f| path.starts_with(&f.path)).max_by_key(|f| f.path.len()).unwrap();
        let (own, mark) = (nearest.path.len() == path.len(), nearest.mark);
        let flag = if self.landed { mark.unwrap() } else { nearest.set };
        let parts: Vec<Vec<Step>> = flags.iter().filter(|f| f.path.len() > path.len() && f.path.starts_with(path)).map(|f| f.path.clone()).collect();
        if parts.is_empty() {
            self.if_set(flag, |s| {
                if own && !s.landed {
                    // First, as the value is not destroyed again if that panics.
                    let zero = s.int(I::I8, 0);
                    s.store(flag, zero);
                    s.mark(mark, false);
                }
                s.destroy(p);
            });
            return;
        }
        let has = |x: Step| parts.iter().any(|q| q[path.len()] == x);
        let inner = |x: Step| [path, &[x]].concat();
        // Each part is noted as gone before it is destroyed, in case that panics.
        let apart = !self.calm && !self.landed;
        if self.l.is_box(p.ty) {
            // Only a box that is there has a pointer to follow.
            self.if_set(flag, |s| {
                if has(IN_BOX) {
                    let q = s.in_box(p);
                    s.drop_path(v, &inner(IN_BOX), &q);
                }
                if path.is_empty() && !s.landed {
                    s.set_flags(v, &[], false);
                }
                s.free_box(p);
            });
        } else if let Kind::Adt(d, args) = self.kind(p.ty)
            && self.l.c.r.defs[d as usize].kind == K::Enum
        {
            let end = self.new_block();
            for (k, x) in self.l.variants(d).into_iter().enumerate() {
                let k = k as u32;
                let fields = self.l.field_types(x, args);
                if !self.can_exist(p.ty, k) || !fields.iter().any(|&t| self.l.needs_drop(t)) {
                    continue;
                }
                let (yes, no) = (self.new_block(), self.new_block());
                let is = self.is_variant(p, k);
                self.cond_br(is, yes, no);
                self.at = yes;
                for f in 0..fields.len() as u32 {
                    let q = self.variant_field(p, k, f);
                    self.own_flag(apart, v, &inner(in_variant(k, f)), q.ty);
                    self.drop_path(v, &inner(in_variant(k, f)), &q);
                }
                self.br(end);
                self.at = no;
            }
            self.br(end);
            self.at = end;
        } else if let Kind::Array(t, n) = self.kind(p.ty) {
            let Kind::Const(n) = self.kind(n) else { return };
            let size = self.layout(t).size;
            for k in 0..n {
                let addr = self.offset(p.addr, k * size);
                let q = Place { addr, meta: None, ty: t, path: None };
                self.own_flag(apart && n <= 32, v, &inner(k as u32), t);
                self.drop_path(v, &inner(k as u32), &q);
            }
        } else {
            for f in 0..self.field_types(p.ty).len() as u32 {
                let q = self.field(p, f);
                let q = self.aligned(p.ty, q);
                self.own_flag(apart, v, &inner(f), q.ty);
                self.drop_path(v, &inner(f), &q);
            }
        }
        if path.is_empty() && !self.landed {
            self.set_flags(v, &[], false);
        }
    }
    /// Asks for a flag of its own for a part of a variable.
    pub fn own_flag(&mut self, on: bool, v: u32, path: &[Step], t: Ty) {
        if on && self.l.needs_drop(t) && !self.vars[v as usize].flags.iter().any(|f| f.path == path) {
            self.partial.insert((v, path.to_vec()));
            self.again = true;
        }
    }
    /// Whether nothing can be in a variable or a part of one yet.
    pub fn is_empty(&mut self, p: &Place) -> bool {
        let Some((v, path)) = &p.path else { return false };
        let flags = &self.vars[*v as usize].flags;
        let set = flags.iter().filter(|f| path.starts_with(&f.path)).max_by_key(|f| f.path.len()).unwrap().set;
        if flags.iter().any(|f| f.path.len() > path.len() && f.path.starts_with(path)) {
            return false;
        }
        let x = self.load(set, I::I8);
        self.const_of(x) == Some(0)
    }
    fn if_set(&mut self, flag: V, f: impl FnOnce(&mut Self)) {
        let (yes, end) = (self.new_block(), self.new_block());
        let x = self.load(flag, I::I8);
        self.cond_br(x, yes, end);
        match self.const_of(x) {
            Some(0) => return self.resume(end),
            Some(_) => {
                self.resume(yes);
                return f(self);
            }
            None => {}
        }
        self.enter(yes);
        f(self);
        self.br(end);
        self.at = end;
    }
    /// Destroys all variables of the scopes from `depth` on, which stay as they are.
    pub fn leave(&mut self, depth: usize) {
        for k in (depth..self.scopes.len()).rev() {
            self.leave_newer(k, 0);
        }
    }
    /// The same for one scope, and only those variables that it did not have when there were `known`.
    pub fn leave_newer(&mut self, scope: usize, known: usize) {
        for i in (known..self.scopes[scope].len()).rev() {
            let v = self.scopes[scope][i];
            let (addr, ty) = (self.vars[v as usize].addr, self.vars[v as usize].ty);
            let p = Place { addr, meta: None, ty, path: Some((v, vec![])) };
            self.drop_path(v, &[], &p);
        }
    }
    /// Writes the code for panics, which destroys what has a value then.
    pub fn land(&mut self) {
        self.landed = true;
        let calls = self.f.insts.iter().any(|i| matches!(i.op, Op::Call { pad: 1, .. }));
        if !calls || self.vars.is_empty() && self.rest.is_none() && !self.stops {
            for i in &mut self.f.insts {
                if let Op::Call { pad, .. } = &mut i.op {
                    *pad = 0;
                }
            }
            return;
        }
        let held = self.start_landing(self.stops);
        self.calm = true;
        for v in std::mem::take(&mut self.order).into_iter().rev() {
            let var = &self.vars[v as usize];
            let (ty, kept, back, mark) = (var.ty, var.kept, var.back, var.flags[0].mark);
            let addr = match kept {
                Kept::At(base, off) => self.offset(base, off),
                Kept::In(p) => self.f.push(self.at, Op::AtomicLoad(p), Some(I::I64)),
            };
            if let Some(to) = back {
                if self.layout(ty).size == 0 {
                    continue;
                }
                self.if_set(mark.unwrap(), |s| {
                    let to = s.f.push(s.at, Op::AtomicLoad(to), Some(I::I64));
                    let size = s.layout(ty).size;
                    // Not `MemCopy`, which lets the optimizer keep the source in registers.
                    let len = s.word(size);
                    s.effect(Op::MemMove { dst: to, src: addr, len });
                });
                continue;
            }
            let p = Place { addr, meta: None, ty, path: None };
            self.drop_path(v, &[], &p);
        }
        if let Some((from, n, k, t)) = self.rest {
            let [from, n, k] = [from, n, k].map(|p| self.f.push(self.at, Op::AtomicLoad(p), Some(I::I64)));
            let one = self.word(1);
            let k = self.bin(Bin::Add, k, one);
            let from = self.element(from, k, t);
            let n = self.bin(Bin::Sub, n, k);
            self.each(from, n, t);
        }
        if self.stops {
            let f = self.l.c.lang.panic_cannot_unwind;
            self.call_fn(f, EMPTY, vec![], NEVER, None);
            return;
        }
        let x = self.load(held, I::I64);
        self.effect(Op::Resume(x));
    }
    /// Begins the block for panics: what it is given, and the memory that has the panic.
    pub fn start_landing(&mut self, ends: bool) -> V {
        let (pad, go) = (self.new_block(), self.new_block());
        let held = self.alloca(8, 8);
        self.known.share(held);
        let x = self.f.push(pad, Op::Caught, Some(I::I64));
        self.f.push(pad, Op::Store { ptr: held, val: x }, None);
        self.f.push(pad, Op::Br(go), None);
        self.pad = Some((pad, ends));
        self.begin(go);
        held
    }
    pub fn end_scope(&mut self, depth: usize) {
        self.leave(depth);
        self.scopes.truncate(depth);
    }
    /// Destroys the value in a place.
    pub fn destroy(&mut self, p: &Place) {
        if self.is_dead() || !self.l.needs_drop(p.ty) {
            return;
        }
        if let Kind::Dyn(..) = self.kind(p.ty) {
            let f = self.load(p.meta.unwrap(), I::I64);
            let zero = self.word(0);
            let any = self.cmp(Cmp::Ne, f, zero);
            let (yes, end) = (self.new_block(), self.new_block());
            self.cond_br(any, yes, end);
            self.at = yes;
            self.call_value(Callee::Ptr(f), vec![(Val::One(p.addr), ERROR)], UNIT, None, false);
            self.br(end);
            self.at = end;
            return;
        }
        let s = self.l.sym(Item::Drop(p.ty));
        let v = self.pointer(p);
        self.call_value(Callee::Sym(s), vec![(v, ERROR)], UNIT, None, false);
    }
    /// Runs `Drop::drop` of the type itself.
    fn drop_itself(&mut self, p: &Place) {
        let f = self.l.method(self.l.c.lang.drop, "drop");
        let l = self.l.c.t.list(&[p.ty]);
        let v = self.pointer(p);
        self.call_fn(f, l, vec![(v, ERROR)], UNIT, None);
    }
    /// Gives back the memory of a box whose content is gone.
    pub fn free_box(&mut self, p: &Place) {
        self.drop_itself(p);
        let q = self.field(p, 1);
        self.destroy(&Place { path: None, ..q });
    }
    /// The body of the function that destroys a type.
    pub fn glue(&mut self, p: &Place) {
        if self.l.future_of(p.ty).is_some() {
            return self.drop_future(p);
        }
        // If something panics on the way, the parts after it are still destroyed.
        let own = matches!(self.kind(p.ty), Kind::Adt(d, _) if self.l.drop_impl(d).is_some());
        if !self.calm
            && !self.l.is_box(p.ty)
            && (matches!(self.kind(p.ty), Kind::Tuple(_) | Kind::Closure(..))
                || matches!(self.kind(p.ty), Kind::Adt(d, _) if self.l.c.r.defs[d as usize].kind == K::Struct))
        {
            let mut parts = vec![];
            for f in 0..self.field_types(p.ty).len() as u32 {
                let q = self.field(p, f);
                if self.l.needs_drop(q.ty) {
                    let q = self.aligned(p.ty, q);
                    parts.push(q);
                }
            }
            if parts.len() + own as usize > 1 && parts.iter().all(|q| q.meta.is_none()) {
                // The last one first, as a panic begins with the variable that came last.
                let mut parts: Vec<(u32, Place)> = parts.into_iter().rev().map(|q| (self.variable(q.addr, q.ty).unwrap(), q)).collect();
                parts.reverse();
                parts.iter().for_each(|q| self.set_flags(q.0, &[], true));
                if own {
                    self.drop_itself(p);
                }
                parts.iter().for_each(|q| self.drop_path(q.0, &[], &q.1));
                return;
            }
        }
        match self.kind(p.ty) {
            Kind::Adt(d, args) => {
                if self.l.is_box(p.ty) {
                    let q = self.in_box(p);
                    if !self.calm && self.l.needs_drop(q.ty) {
                        // Its memory is given back also if what is in it panics.
                        self.partial.insert((self.vars.len() as u32, vec![IN_BOX]));
                        let v = self.variable(p.addr, p.ty).expect("a box is destroyed");
                        self.set_flags(v, &[], true);
                        return self.drop_path(v, &[], p);
                    }
                    self.destroy(&q);
                    return self.free_box(p);
                }
                let kind = self.l.c.r.defs[d as usize].kind;
                if kind == K::Enum {
                    return self.enum_glue(p, d, args);
                }
                if own {
                    self.drop_itself(p);
                }
                if kind == K::Struct {
                    self.all_fields(p);
                }
            }
            Kind::Tuple(_) | Kind::Closure(..) => self.all_fields(p),
            Kind::Array(t, n) => {
                let Kind::Const(n) = self.kind(n) else { return };
                let n = self.word(n);
                self.each(p.addr, n, t);
            }
            Kind::Slice(t) => self.each(p.addr, p.meta.unwrap(), t),
            Kind::Dyn(..) => self.destroy(p),
            _ => {}
        }
    }
    fn enum_glue(&mut self, p: &Place, d: u32, args: List) {
        let own = self.l.drop_impl(d).is_some();
        // Each variant that has something to destroy, with the fields that have.
        let mut variants: Vec<(u32, Vec<u32>)> = vec![];
        for (k, x) in self.l.variants(d).into_iter().enumerate() {
            let fields = self.l.field_types(x, args);
            let list: Vec<u32> = (0..fields.len() as u32).filter(|&f| self.l.needs_drop(fields[f as usize])).collect();
            if !list.is_empty() && self.can_exist(p.ty, k as u32) {
                variants.push((k as u32, list));
            }
        }
        // If something panics on the way, what comes after it is still destroyed.
        let calm = self.calm;
        let noted = |list: &[u32]| !calm && list.len() + own as usize > 1;
        let paths: Vec<Vec<Step>> = variants.iter().filter(|v| noted(&v.1)).flat_map(|(k, list)| list.iter().map(|&f| vec![in_variant(*k, f)])).collect();
        let v = (!paths.is_empty()).then(|| {
            let n = self.vars.len() as u32;
            self.partial.extend(paths.into_iter().map(|path| (n, path)));
            self.variable(p.addr, p.ty).expect("an enum is destroyed")
        });
        if own {
            v.iter().for_each(|&v| self.set_flags(v, &[], true));
            self.drop_itself(p);
        }
        for (k, list) in variants {
            let (yes, no) = (self.new_block(), self.new_block());
            let is = self.is_variant(p, k);
            self.cond_br(is, yes, no);
            self.at = yes;
            let v = v.filter(|_| noted(&list));
            if let Some(v) = v
                && !own
            {
                list.iter().for_each(|&f| self.set_flags(v, &[in_variant(k, f)], true));
            }
            for f in list {
                let q = self.variant_field(p, k, f);
                match v {
                    Some(v) => self.drop_path(v, &[in_variant(k, f)], &q),
                    None => self.destroy(&q),
                }
            }
            self.effect(Op::Ret([].into()));
            self.at = no;
        }
    }
    /// A field of something packed is moved to where it may be referred to.
    fn aligned(&mut self, of: Ty, p: Place) -> Place {
        let l = self.layout(p.ty);
        if !self.packed(of).is_some_and(|n| n < l.align) || !l.sized || !self.l.needs_drop(p.ty) {
            return p;
        }
        let v = self.load_val(p.addr, p.ty);
        let addr = self.temp(p.ty);
        self.store_val(addr, v, p.ty);
        Place { addr, ..p }
    }
    fn all_fields(&mut self, p: &Place) {
        for f in 0..self.field_types(p.ty).len() as u32 {
            let q = self.field(p, f);
            let q = self.aligned(p.ty, q);
            self.destroy(&q);
        }
    }
    fn each(&mut self, p: V, n: V, t: Ty) {
        let k = (!self.calm).then(|| {
            let zero = self.word(0);
            let rest = [p, n, zero].map(|x| self.keep_word(x));
            self.rest = Some((rest[0], rest[1], rest[2], t));
            rest[2]
        });
        self.repeat(n, |s, i| {
            if let Some(ptr) = k {
                s.f.push(s.at, Op::AtomicStore { ptr, val: i, fence: false }, None);
            }
            let addr = s.element(p, i, t);
            let q = s.at_addr(addr, t);
            s.destroy(&q);
        });
    }
}
