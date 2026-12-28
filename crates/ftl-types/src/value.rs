//! Values of constants in types, such as `[u8; Self::BITS / 8]`, where which impl or function is
//! meant depends on them. Only whole numbers and `bool` are known here; anything else is for the
//! interpreter that makes the data of all other constants, which is much slower to ask.

use std::rc::Rc;
use std::sync::OnceLock;

use ftl_syntax::Kind as K;

use crate::infer::{Answer, Because};
use crate::items::Cx;
use crate::tree::*;
use crate::ty::*;

/// What the type checker asks the crate that uses it, which works on finished bodies.
pub struct Answers {
    /// The value of `Kind::Anon(n, args)`.
    pub number: fn(&mut Cx, u32, List) -> Option<u128>,
    /// The types of what a closure captures, in terms of the parameters of the item that it is in.
    pub captured: fn(&mut Cx, u32) -> Vec<Ty>,
}
pub static ANSWERS: OnceLock<Answers> = OnceLock::new();

/// What a body is evaluated with.
struct Frame {
    tree: Rc<Tree>,
    args: List,
    locals: Vec<(u32, u128)>,
}

impl Cx<'_> {
    /// The value of `Kind::Anon(n, args)`, if it does not depend on anything unknown.
    pub fn anon_value(&mut self, n: u32, args: List) -> Option<Ty> {
        // In `impl<T> Named<{ hash("name") }> for List<T>` it has nothing to do with `T`.
        let closed = self.t.any(args, INFER | PARAM | ALIAS | HIDDEN);
        let args = if closed { EMPTY } else { args };
        if let Some(&t) = self.values.get(&(n, args)) {
            return t;
        }
        // While it is looked for it depends on itself.
        self.values.insert((n, args), None);
        let tree = self.anon_tree(n);
        if closed && self.mentions_params(&tree) {
            return None;
        }
        let of = tree.ret;
        let known = tree.problems.is_empty();
        let v = match self.evaluate(tree, args, vec![], 0) {
            None if known => ANSWERS.get().and_then(|f| (f.number)(self, n, args)),
            v => v,
        };
        let v = v.map(|v| self.t.number(v, of));
        self.values.insert((n, args), v);
        v
    }
    /// What a closure captures, if its body is known by now.
    pub fn captured_types(&mut self, n: u32, args: List) -> Option<Vec<Ty>> {
        let tree = self.closures[n as usize].tree;
        let known = if tree & ANON != 0 { self.anon_trees.contains_key(&(tree ^ ANON)) } else { self.trees.contains_key(&tree) };
        if !known {
            return None;
        }
        let all = match self.captured.get(&n) {
            Some(l) => l.clone(),
            None => {
                let l: Rc<Vec<Ty>> = Rc::new((ANSWERS.get()?.captured)(self, n));
                self.captured.insert(n, l.clone());
                l
            }
        };
        Some(all.iter().map(|&t| self.instantiate(t, args)).collect())
    }
    fn mentions_params(&self, tree: &Tree) -> bool {
        tree.exprs.iter().any(|x| {
            self.t.has(x.ty, PARAM)
                || match x.e {
                    E::Param(_) => true,
                    E::Const(_, l) => self.t.any(l, PARAM),
                    E::OffsetOf(t, _) | E::For(_, _, _, t, _) | E::Try(_, t, _, _) => self.t.has(t, PARAM),
                    _ => false,
                }
        })
    }
    fn evaluate(&mut self, tree: Rc<Tree>, args: List, locals: Vec<(u32, u128)>, depth: u32) -> Option<u128> {
        if depth > 60 || !tree.problems.is_empty() {
            return None;
        }
        let root = tree.root;
        self.number_of(&mut Frame { tree, args, locals }, root, depth)
    }
    /// A constant for its arguments, or what an impl says about one of a trait.
    fn known_const(&mut self, d: u32, args: List, depth: u32) -> Option<u128> {
        let of = self.around(d);
        if of == 0 || self.r.defs[of as usize].kind != K::Trait {
            let tree = self.tree(d);
            return self.evaluate(tree, args, vec![], depth + 1);
        }
        let n = self.generics(of).identity.len();
        let first = self.t.get(args)[..n].to_vec();
        let first = self.t.list(&first);
        let Answer::Yes(Because::Impl(i, own)) = self.select(of, first, 0, &mut vec![]) else { return None };
        let own = self.resolve_list(own);
        let (item, own) = match self.in_impl(i, d) {
            Some(item) => (item, own),
            None => (d, first),
        };
        let tree = self.tree(item);
        self.evaluate(tree, own, vec![], depth + 1)
    }
    /// The size and alignment of types that need no more than this to know them.
    fn plain_layout(&mut self, t: Ty) -> Option<(u64, u64)> {
        let t = self.known(t);
        Some(match self.t.kind(t) {
            // bool char str i8 i16 i32 i64 i128 isize u8 u16 u32 u64 u128 usize f16 f32 f64 f128
            Kind::Prim(2) => return None,
            Kind::Prim(k) => {
                let n = [1, 4, 0, 1, 2, 4, 8, 16, 8, 1, 2, 4, 8, 16, 8, 2, 4, 8, 16][k as usize];
                (n, n)
            }
            Kind::Array(u, n) => {
                let (size, align) = self.plain_layout(u)?;
                let Kind::Const(n) = self.kind(n) else { return None };
                (size.checked_mul(n)?, align)
            }
            Kind::FnPtr(..) => (8, 8),
            _ => return None,
        })
    }
    /// The bits of a type for numbers, and whether they may be negative.
    fn width(&self, t: Ty) -> Option<(u32, bool)> {
        let sizes = [8, 16, 32, 64, 128, 64];
        match self.t.kind(t) {
            Kind::Prim(0) => Some((8, false)),
            Kind::Prim(1) => Some((32, false)),
            Kind::Prim(k @ 3..=8) => Some((sizes[k as usize - 3], true)),
            Kind::Prim(k @ 9..=14) => Some((sizes[k as usize - 9], false)),
            _ => None,
        }
    }
    /// The number of elements of a constant list, or of bytes of a text.
    fn length_of(&mut self, tree: &Rc<Tree>, args: List, x: Id, depth: u32) -> Option<u128> {
        if depth > 60 || !tree.problems.is_empty() {
            return None;
        }
        let x = &tree.exprs[x as usize];
        let t = self.instantiate(x.ty, args);
        let t = match self.kind(t) {
            Kind::Ref(_, u) => u,
            _ => t,
        };
        if let Kind::Array(_, n) = self.kind(t)
            && let Kind::Const(n) = self.kind(n)
        {
            return Some(n as u128);
        }
        match x.e {
            E::Str(ref s) => Some(s.len() as u128),
            E::Coerce(a) | E::Ref(false, a) | E::Deref(a) | E::Block(_, Some(a)) => self.length_of(tree, args, a, depth),
            E::Const(d, l) => {
                let of = self.around(d);
                if of != 0 && self.r.defs[of as usize].kind == K::Trait {
                    return None;
                }
                let l = self.t.subst_list(l, args);
                let l = self.normalize_list(l);
                let tree = self.tree(d);
                self.length_of(&tree, l, tree.root, depth + 1)
            }
            _ => None,
        }
    }
    /// The value of an expression, as the bits that it has in memory.
    fn number_of(&mut self, f: &mut Frame, id: Id, depth: u32) -> Option<u128> {
        let (e, ty) = (f.tree.exprs[id as usize].e.clone(), f.tree.exprs[id as usize].ty);
        let literal = matches!(e, E::Int(_));
        let v = match e {
            E::Int(v) => v.get(),
            E::Param(t) => {
                let t = self.instantiate(t, f.args);
                match self.t.kind(t) {
                    Kind::Const(v) => v as u128,
                    Kind::Wide(lo, hi) => (hi as u128) << 64 | lo as u128,
                    _ => return None,
                }
            }
            E::Local(l) => f.locals.iter().rev().find(|x| x.0 == l)?.1,
            E::Const(d, l) => {
                let l = self.t.subst_list(l, f.args);
                let l = self.normalize_list(l);
                self.known_const(d, l, depth)?
            }
            E::Bin(op, a, b) => {
                let (x, y) = (self.number_of(f, a, depth)?, self.number_of(f, b, depth)?);
                let (bits, signed) = self.width(f.tree.exprs[a as usize].ty)?;
                if !signed {
                    return match op {
                        K::Add => x.checked_add(y),
                        K::Sub => x.checked_sub(y),
                        K::Mul => x.checked_mul(y),
                        K::Div => x.checked_div(y),
                        K::Rem => x.checked_rem(y),
                        K::Shl if y < bits as u128 => return Some(x << y & u128::MAX >> (128 - bits)),
                        K::Shr if y < bits as u128 => Some(x >> y),
                        K::BitAnd => Some(x & y),
                        K::BitOr => Some(x | y),
                        K::BitXor => Some(x ^ y),
                        K::Eq => Some((x == y) as u128),
                        K::Ne => Some((x != y) as u128),
                        K::Lt => Some((x < y) as u128),
                        K::Le => Some((x <= y) as u128),
                        K::Gt => Some((x > y) as u128),
                        K::Ge => Some((x >= y) as u128),
                        _ => None,
                    }
                    .filter(|v| v >> (bits - 1) <= 1);
                } else {
                    // The amount of a shift may have another type.
                    let (x, z) = (extended(x, bits), extended(y, bits));
                    let v = match op {
                        K::Add => x.checked_add(z)?,
                        K::Sub => x.checked_sub(z)?,
                        K::Mul => x.checked_mul(z)?,
                        K::Div => x.checked_div(z)?,
                        K::Rem => x.checked_rem(z)?,
                        K::Shl if y < bits as u128 => return Some((x << y) as u128 & u128::MAX >> (128 - bits)),
                        K::Shr if y < bits as u128 => x >> y,
                        K::BitAnd => x & z,
                        K::BitOr => x | z,
                        K::BitXor => x ^ z,
                        K::Eq => (x == z) as i128,
                        K::Ne => (x != z) as i128,
                        K::Lt => (x < z) as i128,
                        K::Le => (x <= z) as i128,
                        K::Gt => (x > z) as i128,
                        K::Ge => (x >= z) as i128,
                        _ => return None,
                    };
                    return kept(v, bits);
                }
            }
            E::And(a, b) => (self.number_of(f, a, depth)? != 0 && self.number_of(f, b, depth)? != 0) as u128,
            E::Or(a, b) => (self.number_of(f, a, depth)? != 0 || self.number_of(f, b, depth)? != 0) as u128,
            E::Not(a) if ty == BOOL => (self.number_of(f, a, depth)? == 0) as u128,
            E::Not(a) => {
                let (bits, _) = self.width(ty)?;
                return Some(!self.number_of(f, a, depth)? & u128::MAX >> (128 - bits));
            }
            E::Neg(a) => {
                let (bits, _) = self.width(ty)?;
                let v = match f.tree.exprs[a as usize].e {
                    // `-128_i8`, where 128 alone is too large.
                    E::Int(v) => i128::try_from(v.get()).ok()?,
                    _ => extended(self.number_of(f, a, depth)?, bits),
                };
                return kept(v.checked_neg()?, bits);
            }
            E::Cast(a) => {
                let v = self.number_of(f, a, depth)?;
                let (from, signed) = self.width(f.tree.exprs[a as usize].ty)?;
                let (bits, _) = self.width(ty)?;
                let v = if signed { extended(v, from) as u128 } else { v };
                return Some(v & u128::MAX >> (128 - bits));
            }
            E::If(c, a, b) => {
                let k = if self.number_of(f, c, depth)? != 0 { a } else { b? };
                self.number_of(f, k, depth)?
            }
            E::Block(list, end) => {
                let before = f.locals.len();
                for s in list {
                    let Stmt::Let(p, Some(x), None) = s else { return None };
                    let P::Bind(l, By::Value, None) = f.tree.pats[p as usize].p else { return None };
                    let v = self.number_of(f, x, depth)?;
                    f.locals.push((l, v));
                }
                let v = self.number_of(f, end?, depth)?;
                f.locals.truncate(before);
                v
            }
            E::Call(g, list) => {
                let t = self.instantiate(f.tree.exprs[g as usize].ty, f.args);
                let Kind::FnDef(d, l) = self.t.kind(t) else { return None };
                let of = self.around(d);
                // `LIST.len()`, whose body is one of the compiler's own.
                if let [x] = *list
                    && of != 0
                    && self.r.defs[of as usize].kind == K::Impl
                    && self.r.s.names.get(self.r.defs[d as usize].name) == "len"
                    && self.r.s.crates[self.r.defs[d as usize].krate as usize].unit.name == "core"
                {
                    let tree = f.tree.clone();
                    return self.length_of(&tree, f.args, x, depth);
                }
                if list.is_empty()
                    && of == 0
                    && matches!(self.r.s.names.get(self.r.defs[d as usize].name), "size_of" | "align_of")
                    && self.r.s.crates[self.r.defs[d as usize].krate as usize].unit.name == "core"
                {
                    let is_size = self.r.s.names.get(self.r.defs[d as usize].name) == "size_of";
                    let t = self.t.at(l, 0);
                    let (size, align) = self.plain_layout(t)?;
                    return Some(if is_size { size } else { align } as u128);
                }
                if self.r.defs[d as usize].kind != K::Fn || of != 0 && self.r.defs[of as usize].kind == K::Trait || self.sig(d).params.len() != list.len() {
                    return None;
                }
                let given: Option<Vec<u128>> = list.iter().map(|&x| self.number_of(f, x, depth)).collect();
                let tree = self.tree(d);
                let mut locals = vec![];
                for (&(p, _), v) in tree.params.iter().zip(given?) {
                    let P::Bind(l, By::Value, None) = tree.pats[p as usize].p else { return None };
                    locals.push((l, v));
                }
                self.evaluate(tree, l, locals, depth + 1)?
            }
            _ => return None,
        };
        // What does not fit into the type is an error, which the compiler finds later.
        let Some((bits, signed)) = self.width(ty) else { return Some(v) };
        if signed && literal { kept(i128::try_from(v).ok()?, bits) } else { (v >> (bits - 1) <= 1).then_some(v) }
    }
}

fn extended(v: u128, bits: u32) -> i128 {
    (v << (128 - bits)) as i128 >> (128 - bits)
}
/// The bits of a number, if it fits.
fn kept(v: i128, bits: u32) -> Option<u128> {
    (extended(v as u128, bits) == v).then_some(v as u128 & u128::MAX >> (128 - bits))
}
