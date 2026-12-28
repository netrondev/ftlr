//! The shape of trees, written as nested lists.

use ftl_syntax::{Ast, Kind as K, Names, parse};

/// Expressions, types and patterns: the kind and children, or the text of a leaf.
fn show(a: &Ast, src: &str, x: u32) -> String {
    let n = a.nodes[x as usize];
    let s = |x: u32| if x == 0 { "_".to_string() } else { show(a, src, x) };
    let list = |at: u32| a.list(at).iter().map(|&x| s(x)).collect::<Vec<_>>().join(" ");
    let text = |t: u32| {
        let at = |t: u32| a.tokens.start[t as usize] as usize;
        src[at(t)..at(t + 1)].trim().to_string()
    };
    match n.kind {
        K::Path => {
            let names: Vec<_> = a
                .list(n.a)
                .iter()
                .map(|&g| {
                    let g = a.nodes[g as usize];
                    let args = if g.a == 0 { String::new() } else { format!("<{}>", list(g.a)) };
                    text(g.tok) + &args
                })
                .collect();
            let of = if n.b == 0 {
                String::new()
            } else {
                let q = a.nodes[n.b as usize];
                format!("<{} as {}>::", s(q.a), s(q.b))
            };
            of + &names.join("::")
        }
        K::Rest => "..".into(),
        K::Literal | K::Wild | K::Lifetime | K::Infer | K::Continue => text(n.tok),
        K::Bind if n.a == 0 => text(n.tok),
        K::Method => {
            let l = a.list(n.b);
            format!("(.{} {} {})", text(a.nodes[l[0] as usize].tok), s(n.a), list(l[1]))
        }
        K::FieldOf => format!("({}.{}{})", s(n.a), text(n.tok), ["", "[0]", "[1]"][n.b as usize]),
        K::Call | K::Match | K::CallPat | K::StructPat | K::StructExpr => format!("({:?} {} {})", n.kind, s(n.a), list(n.b)),
        K::Block | K::TupleExpr | K::ArrayExpr | K::TupleType | K::TuplePat | K::SlicePat | K::Or | K::Dyn => format!("({:?} {})", n.kind, list(n.a)),
        K::If | K::Arm => format!("({:?} {})", n.kind, list(n.a)),
        K::Closure => format!("(Closure {} {})", list(a.list(n.a)[0]), s(a.list(n.a)[2])),
        K::Let => format!("(Let {})", list(n.a)),
        K::While | K::For => format!("({:?} {})", n.kind, a.list(n.a).iter().take(2).map(|&x| s(x)).collect::<Vec<_>>().join(" ")),
        K::Bound
        | K::Return
        | K::Break
        | K::Semi
        | K::Paren
        | K::Neg
        | K::Not
        | K::Deref
        | K::Try
        | K::Ref
        | K::RefMut
        | K::RawConst
        | K::RawMut
        | K::RefPat
        | K::Loop => {
            format!("({:?} {})", n.kind, s(n.a))
        }
        K::MacroCall => format!("{}!", s(n.a)),
        _ => format!("({:?} {} {})", n.kind, s(n.a), s(n.b)),
    }
}

/// Parses `body` as that of a function and shows its statements.
fn stmts(body: &str) -> String {
    let src = format!("fn f() {{ {body} }}");
    let a = parse(&src, &mut Names::default()).unwrap_or_else(|e| panic!("{src}: {e:?}"));
    let f = a.nodes[a.list(a.nodes[a.root as usize].a)[0] as usize];
    let s = show(&a, &src, a.list(f.a)[4]);
    s["(Block ".len()..s.len() - 1].to_string()
}

fn fails(body: &str) {
    let src = format!("fn f() {{ {body} }}");
    assert!(parse(&src, &mut Names::default()).is_err(), "{src}");
}

#[test]
fn operators() {
    assert_eq!(stmts("a + b * c - d"), "(Sub (Add a (Mul b c)) d)");
    assert_eq!(stmts("a = b = c"), "(Assign a (Assign b c))");
    assert_eq!(stmts("a || b && c == d | e ^ f & g << h + i"), "(LogicOr a (And b (Eq c (BitOr d (BitXor e (BitAnd f (Shl g (Add h i))))))))");
    assert_eq!(stmts("-a.b(c)?.d as u8 as u16 * 2"), "(Mul (Cast (Cast (Neg ((Try (.b a c)).d)) u8) u16) 2)");
    assert_eq!(stmts("a >>= b >> c"), "(AssignOp a (Shr b c))");
    assert_eq!(stmts("a..b + 1"), "(Range a (Add b 1))");
    assert_eq!(stmts("&a[..]"), "(Ref (Index a (Range _ _)))");
    assert_eq!(stmts("a & &b"), "(BitAnd a (Ref b))");
    assert_eq!(stmts("a && &&b"), "(And a (Ref (Ref b)))");
    assert_eq!(stmts("*a = -1"), "(Assign (Deref a) (Neg 1))");
    assert_eq!(stmts("&raw const a.b"), "(RawConst (a.b))");
    fails("a == b == c");
    fails("a < b > c");
}

#[test]
fn closures_and_jumps() {
    assert_eq!(stmts("|a, b| a + b"), "(Closure (Param a _) (Param b _) (Add a b))");
    assert_eq!(stmts("x || return y || z"), "(LogicOr x (Return (LogicOr y z)))");
    assert_eq!(stmts("return ::a"), "(Return a)");
    assert_eq!(stmts("move || a.b"), "(Closure  (a.b))");
}

#[test]
fn statements() {
    assert_eq!(stmts("if a {} *b = 1"), "(If a (Block ) _) (Assign (Deref b) 1)");
    assert_eq!(stmts("match a {} - 1"), "(Match a ) (Neg 1)");
    assert_eq!(stmts("match a { b => c }.d + 1"), "(Add ((Match a (Arm b _ c)).d) 1)");
    assert_eq!(stmts("let x = if a { b } else { c } + 1;"), "(Let x _ (Add (If a (Block b) (Block c)) 1) _)");
    assert_eq!(stmts("a!{} b!(c) + 1"), "a! (Add b! 1)");
    assert_eq!(stmts("match a { 1 => if b {} | 2 => {} &3 => d }"), "(Match a (Arm 1 _ (If b (Block ) _)) (Arm 2 _ (Block )) (Arm (RefPat 3) _ d))");
    fails("a b");
}

#[test]
fn structs_and_blocks() {
    assert_eq!(stmts("if a == b { c }"), "(If (Eq a b) (Block c) _)");
    assert_eq!(stmts("if (A { b }) == c {}"), "(If (Eq (Paren (StructExpr A (FieldInit _ _))) c) (Block ) _)");
    assert_eq!(stmts("for x in y { z }"), "(For x y)");
    assert_eq!(stmts("if let Some(x) = a && b || c {}"), "(If (LogicOr (And (LetCond (CallPat Some x) a) b) c) (Block ) _)");
}

#[test]
fn numbers_and_fields() {
    assert_eq!(stmts("a.0.1"), "((a.0.1[0]).0.1[1])");
    assert_eq!(stmts("a.0.b"), "((a.0).b)");
    assert_eq!(stmts("1.max(2)"), "(.max 1 2)");
    assert_eq!(stmts("1..2"), "(Range 1 2)");
    assert_eq!(stmts("1. + 2e-3"), "(Add 1. 2e-3)");
}

#[test]
fn types_and_paths() {
    assert_eq!(stmts("a::<Vec<Vec<u8>>>(b)"), "(Call a<Vec<Vec<u8>>> b)");
    assert_eq!(stmts("<A as B<C>>::d()"), "(Call <A as B<C>>::d )");
    assert_eq!(stmts("a < b"), "(Lt a b)");
    assert_eq!(stmts("(a as usize) < b"), "(Lt (Paren (Cast a usize)) b)");
    // rustc refuses this, as `<` starts arguments of the type. Here it is read as it is meant, for
    // `1 as $t << 3` in macros.
    assert_eq!(stmts("a as usize < b"), "(Lt (Cast a usize) b)");
    assert_eq!(stmts("let x: &'a dyn A = b;"), "(Let x (Ref (Dyn (Bound A))) b _)");
}

#[test]
fn patterns() {
    assert_eq!(stmts("let (a, .., B(ref c)) = d;"), "(Let (TuplePat a .. (CallPat B c)) _ d _)");
    assert_eq!(stmts("match a { 1..=2 | 5.. => b }"), "(Match a (Arm (Or (RangeInclusive 1 2) (Range 5 _)) _ b))");
}

#[test]
fn tokens() {
    assert_eq!(stmts("'a'; 'b: loop {}"), "(Semi 'a') (Loop (Block ))");
    assert_eq!(stmts(r###"r#"a"b"#; b'\''; "\"" /* x /* y */ */"###), r###"(Semi r#"a"b"#) (Semi b'\'') "\"" /* x /* y */ */"###);
    fails("(a]");
    fails("\"a");
    fails("/* /* */");
}
