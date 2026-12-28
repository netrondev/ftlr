//! Each test builds IR, links the object with a C driver through `cc`, and runs it. The C side is
//! compiled by the system compiler, so calls in both directions check the calling convention.

use ftl_ir::{Bin::*, Conv::*, Un::*, *};
use std::process::Command;

fn run(name: &str, m: &Module, c: &str) -> String {
    let plain = build(name, m, c);
    for level in [ftl_opt::Level::Quick, ftl_opt::Level::Full] {
        let mut m = m.clone();
        m.syms.iter_mut().for_each(|s| {
            if let Def::Func(f) = &mut s.def {
                f.prune()
            }
        });
        ftl_opt::optimize(&mut m, level);
        assert_eq!(build(&format!("{name}-{level:?}"), &m, c), plain, "{level:?} changes the result");
    }
    plain
}

fn build(name: &str, m: &Module, c: &str) -> String {
    for s in &m.syms {
        if let Def::Func(f) = &s.def {
            verify(f).unwrap_or_else(|e| panic!("{}: {e}\n{f}", s.name));
        }
    }
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("t.o"), ftl_x64::write_object(m).unwrap()).unwrap();
    std::fs::write(dir.join("main.c"), format!("#include <stdio.h>\n#include <stdint.h>\n#include <math.h>\n{c}")).unwrap();
    let cc = Command::new("cc").current_dir(&dir).args(["-O1", "-w", "main.c", "t.o", "-o", "t", "-lm"]).output().unwrap();
    assert!(cc.status.success(), "{}", String::from_utf8_lossy(&cc.stderr));
    let out = Command::new(dir.join("t")).output().unwrap();
    assert!(out.status.success(), "{:?}\n{}", out.status, String::from_utf8_lossy(&out.stdout));
    String::from_utf8(out.stdout).unwrap()
}

fn sig(params: &[Ty], rets: &[Ty]) -> Sig {
    Sig { params: params.iter().map(|&t| Param::Val(t)).collect(), rets: rets.to_vec() }
}

fn func(m: &mut Module, name: &str, s: Sig, body: impl FnOnce(&mut Builder)) -> Sym {
    let mut f = Function::new(s);
    let b = f.new_block();
    body(&mut Builder::new(&mut f, b));
    let id = m.declare(name, Linkage::Export);
    m.define(id, Def::Func(Box::new(f)));
    id
}

#[test]
fn loop_and_recursion() {
    let mut m = Module::default();
    // sum of i*i for i in 0..n
    func(&mut m, "squares", sig(&[Ty::I64], &[Ty::I64]), |b| {
        let n = b.param(0);
        let zero = b.iconst(Ty::I64, 0);
        let entry = b.at;
        let (head, body, exit) = (b.f.new_block(), b.f.new_block(), b.f.new_block());
        b.br(head);
        b.at = head;
        let i = b.emit(Op::Phi(vec![]), Ty::I64);
        let s = b.emit(Op::Phi(vec![]), Ty::I64);
        let c = b.cmp(Cmp::Slt, i, n);
        b.cond_br(c, body, exit);
        b.at = body;
        let sq = b.bin(Mul, i, i);
        let s2 = b.bin(Add, s, sq);
        let one = b.iconst(Ty::I64, 1);
        let i2 = b.bin(Add, i, one);
        b.br(head);
        b.f.insts[i.idx()].op = Op::Phi(vec![(entry, zero), (body, i2)]);
        b.f.insts[s.idx()].op = Op::Phi(vec![(entry, zero), (body, s2)]);
        b.at = exit;
        b.ret(&[s]);
    });
    let fib = m.declare("fib", Linkage::Export);
    let s = sig(&[Ty::I32], &[Ty::I32]);
    let mut f = Function::new(s.clone());
    let (e, base, rec) = (f.new_block(), f.new_block(), f.new_block());
    let mut b = Builder::new(&mut f, e);
    let n = b.param(0);
    let two = b.iconst(Ty::I32, 2);
    let c = b.cmp(Cmp::Slt, n, two);
    b.cond_br(c, base, rec);
    b.at = base;
    b.ret(&[n]);
    b.at = rec;
    let one = b.iconst(Ty::I32, 1);
    let n1 = b.bin(Sub, n, one);
    let n2 = b.bin(Sub, n, two);
    let x = b.call(Callee::Sym(fib), s.clone(), &[n1]);
    let y = b.call(Callee::Sym(fib), s, &[n2]);
    let r = b.bin(Add, x, y);
    b.ret(&[r]);
    m.define(fib, Def::Func(Box::new(f)));
    let c = "long squares(long); int fib(int); int main(){ printf(\"%ld %d\", squares(1000), fib(25)); }";
    assert_eq!(run("loops", &m, c), "332833500 75025");
}

/// Swapping phis: a naive sequential copy would lose one of the values.
#[test]
fn parallel_phis() {
    let mut m = Module::default();
    func(&mut m, "swap_n", sig(&[Ty::I64, Ty::I64, Ty::I64], &[Ty::I64, Ty::I64]), |b| {
        let (x0, y0, n0) = (b.param(0), b.param(1), b.param(2));
        let entry = b.at;
        let (head, body, exit) = (b.f.new_block(), b.f.new_block(), b.f.new_block());
        b.br(head);
        b.at = head;
        let phis: Vec<_> = (0..3).map(|_| b.emit(Op::Phi(vec![]), Ty::I64)).collect();
        let zero = b.iconst(Ty::I64, 0);
        let c = b.cmp(Cmp::Ne, phis[2], zero);
        b.cond_br(c, body, exit);
        b.at = body;
        let one = b.iconst(Ty::I64, 1);
        let n = b.bin(Sub, phis[2], one);
        b.br(head);
        for (k, (init, next)) in [(x0, phis[1]), (y0, phis[0]), (n0, n)].into_iter().enumerate() {
            b.f.insts[phis[k].idx()].op = Op::Phi(vec![(entry, init), (body, next)]);
        }
        b.at = exit;
        b.ret(&[phis[0], phis[1]]);
    });
    let c = "struct P{long a,b;}; struct P swap_n(long,long,long);
        int main(){ struct P p=swap_n(1,2,3), q=swap_n(1,2,4); printf(\"%ld %ld %ld %ld\",p.a,p.b,q.a,q.b); }";
    assert_eq!(run("phis", &m, c), "2 1 1 2");
}

const INTS: [(Ty, &str); 4] = [(Ty::I8, "8"), (Ty::I16, "16"), (Ty::I32, "32"), (Ty::I64, "64")];

/// Every integer operation at every width on edge values, against the C compiler's answer.
#[test]
fn integer_ops_match_c() {
    let mut m = Module::default();
    let (mut decls, mut checks) = (String::new(), String::new());
    let ops: [(Bin, &str, &str, &str); 13] = [
        (Add, "u", "(u)((u)a + (u)b)", "1"),
        (Sub, "u", "(u)((u)a - (u)b)", "1"),
        (Mul, "u", "(u)((uint64_t)a * (uint64_t)b)", "1"),
        (SDiv, "s", "(s)a / (s)b", "b && !((s)b == -1 && (u)a == (u)1 << (W-1))"),
        (SRem, "s", "(s)a % (s)b", "b && !((s)b == -1 && (u)a == (u)1 << (W-1))"),
        (UDiv, "u", "a / b", "b"),
        (URem, "u", "a % b", "b"),
        (And, "u", "a & b", "1"),
        (Or, "u", "a | b", "1"),
        (Xor, "u", "a ^ b", "1"),
        (Shl, "u", "(uint64_t)a << b", "b < W"),
        (Shr, "u", "a >> b", "b < W"),
        (Sar, "s", "(s)a >> b", "b < W"),
    ];
    let cmps = [
        (Cmp::Eq, "a == b"),
        (Cmp::Ne, "a != b"),
        (Cmp::Slt, "(s)a < (s)b"),
        (Cmp::Sle, "(s)a <= (s)b"),
        (Cmp::Sgt, "(s)a > (s)b"),
        (Cmp::Sge, "(s)a >= (s)b"),
        (Cmp::Ult, "a < b"),
        (Cmp::Ule, "a <= b"),
        (Cmp::Ugt, "a > b"),
        (Cmp::Uge, "a >= b"),
    ];
    let ovfs =
        [(Ovf::SAdd, "s", "add"), (Ovf::UAdd, "u", "add"), (Ovf::SSub, "s", "sub"), (Ovf::USub, "u", "sub"), (Ovf::SMul, "s", "mul"), (Ovf::UMul, "u", "mul")];
    for (ty, w) in INTS {
        let mut check = |name: String, ret: &str, want: String, when: &str, two: bool| {
            let (p, a) = if two { (format!("uint{w}_t,uint{w}_t"), "a,b") } else { (format!("uint{w}_t"), "a") };
            decls += &format!("{ret} {name}({p});\n");
            checks += &format!(
                "#define W {w}\n{{ typedef uint{w}_t u; typedef int{w}_t s; for(int i=0;i<N;i++)for(int j=0;j<N;j++){{ u a=V[i],b=V[j]; \
                 if({when}){{ {ret} g={name}({a}), x=({ret})({want}); n++; if(g!=x) bad(\"{name}\",a,b,g,x); }} }} }}\n#undef W\n"
            );
        };
        for (op, s, want, when) in ops {
            let name = format!("{op:?}{w}").to_lowercase() + "_";
            func(&mut m, &name, sig(&[ty, ty], &[ty]), |b| {
                let (x, y) = (b.param(0), b.param(1));
                let r = b.bin(op, x, y);
                b.ret(&[r]);
            });
            check(name, &format!("{}int{w}_t", if s == "u" { "u" } else { "" }), want.into(), when, true);
        }
        for (op, want) in cmps {
            let name = format!("cmp{op:?}{w}");
            func(&mut m, &name, sig(&[ty, ty], &[Ty::I8]), |b| {
                let (x, y) = (b.param(0), b.param(1));
                let r = b.cmp(op, x, y);
                b.ret(&[r]);
            });
            check(name, "uint8_t", want.into(), "1", true);
        }
        for (op, s, c) in ovfs {
            let name = format!("ovf{op:?}{w}");
            func(&mut m, &name, sig(&[ty, ty], &[Ty::I8]), |b| {
                let (x, y) = (b.param(0), b.param(1));
                let r = b.emit(Op::Ovf(op, x, y), Ty::I8);
                b.ret(&[r]);
            });
            check(name, "uint8_t", format!("({{ {s} r; __builtin_{c}_overflow(({s})a,({s})b,&r); }})"), "1", true);
        }
        for (op, want) in [
            (Neg, "-a"),
            (Not, "~a"),
            (Popcnt, "__builtin_popcountll(a)"),
            (Clz, "a ? __builtin_clzll(a) - (64 - W) : W"),
            (Ctz, "a ? __builtin_ctzll(a) : W"),
            (Bswap, "__builtin_bswap64(a) >> (64 - W)"),
        ] {
            let name = format!("un{op:?}{w}");
            func(&mut m, &name, sig(&[ty], &[ty]), |b| {
                let x = b.param(0);
                let r = b.un(op, x);
                b.ret(&[r]);
            });
            check(name, &format!("uint{w}_t"), want.into(), "j == 0", false);
        }
        for (op, l, r) in [(Rotl, "<<", ">>"), (Rotr, ">>", "<<")] {
            let name = format!("rot{op:?}{w}");
            func(&mut m, &name, sig(&[ty, ty], &[ty]), |b| {
                let (x, y) = (b.param(0), b.param(1));
                let r = b.bin(op, x, y);
                b.ret(&[r]);
            });
            check(name, &format!("uint{w}_t"), format!("b ? (u)(a {l} b) | (u)(a {r} (W-b)) : a"), "b < W", true);
        }
        for (to, tw) in INTS.into_iter().filter(|t| t.0.size() > ty.size()) {
            for (op, u) in [(SExt, ""), (ZExt, "u")] {
                let name = format!("{op:?}{w}to{tw}");
                func(&mut m, &name, sig(&[ty], &[to]), |b| {
                    let x = b.param(0);
                    let r = b.conv(op, x, to);
                    b.ret(&[r]);
                });
                check(name, &format!("{u}int{tw}_t"), format!("({u}int{w}_t)a"), "j == 0", false);
            }
        }
    }
    let c = format!(
        "{decls}
        static uint64_t V[]={{0,1,2,3,5,7,8,15,16,31,32,63,64,100,127,128,129,255,256,32767,32768,65535,65536,0x7fffffff,
          0x80000000,0xffffffff,0x100000000,0x123456789abcdef0,0x7fffffffffffffff,0x8000000000000000,-2,-1,-7,-128,-32768}};
        #define N (int)(sizeof V/sizeof*V)
        static int fails; static long n;
        static void bad(const char*f,uint64_t a,uint64_t b,uint64_t g,uint64_t x){{ if(fails++<20) printf(\"%s(%lx,%lx)=%lx want %lx\\n\",f,a,b,g,x); }}
        int main(){{\n{checks}\n if(!fails) printf(\"ok %d\", n>50000); }}"
    );
    assert_eq!(run("ints", &m, &c), "ok 1");
}

#[test]
fn floats_match_c() {
    let mut m = Module::default();
    let (mut decls, mut checks) = (String::new(), String::new());
    for (ty, c) in [(Ty::F64, "double"), (Ty::F32, "float")] {
        for (op, o) in [(FAdd, "+"), (FSub, "-"), (FMul, "*"), (FDiv, "/")] {
            let name = format!("{op:?}_{c}");
            func(&mut m, &name, sig(&[ty, ty], &[ty]), |b| {
                let (x, y) = (b.param(0), b.param(1));
                let r = b.bin(op, x, y);
                b.ret(&[r]);
            });
            decls += &format!("{c} {name}({c},{c});\n");
            checks += &format!("FOR2({c}) {{ {c} g={name}(a,b), x=a{o}b; if(!same(g,x)) bad(\"{name}\",a,b); }}\n");
        }
        for (op, o) in [(Cmp::FEq, "=="), (Cmp::FNe, "!="), (Cmp::FLt, "<"), (Cmp::FLe, "<="), (Cmp::FGt, ">"), (Cmp::FGe, ">=")] {
            let name = format!("{op:?}_{c}");
            func(&mut m, &name, sig(&[ty, ty], &[Ty::I8]), |b| {
                let (x, y) = (b.param(0), b.param(1));
                let r = b.cmp(op, x, y);
                b.ret(&[r]);
            });
            decls += &format!("uint8_t {name}({c},{c});\n");
            checks += &format!("FOR2({c}) if({name}(a,b)!=(a{o}b)) bad(\"{name}\",a,b);\n");
        }
        for (op, e) in [(FNeg, "-a"), (FAbs, "fabs(a)"), (FSqrt, if ty == Ty::F64 { "sqrt(a)" } else { "sqrtf(a)" })] {
            let name = format!("{op:?}_{c}");
            func(&mut m, &name, sig(&[ty], &[ty]), |b| {
                let x = b.param(0);
                let r = b.un(op, x);
                b.ret(&[r]);
            });
            decls += &format!("{c} {name}({c});\n");
            checks += &format!("FOR2({c}) if(!same({name}(a),({c})({e}))) bad(\"{name}\",a,b);\n");
        }
        for (u, to_f, to_i) in [("", SIToF, FToSI), ("u", UIToF, FToUI)] {
            let (n1, n2) = (format!("from{u}_{c}"), format!("to{u}_{c}"));
            func(&mut m, &n1, sig(&[Ty::I64], &[ty]), |b| {
                let x = b.param(0);
                let r = b.conv(to_f, x, ty);
                b.ret(&[r]);
            });
            func(&mut m, &n2, sig(&[ty], &[Ty::I64]), |b| {
                let x = b.param(0);
                let r = b.conv(to_i, x, Ty::I64);
                b.ret(&[r]);
            });
            decls += &format!("{c} {n1}(uint64_t); uint64_t {n2}({c});\n");
            checks += &format!(
                "for(int i=0;i<NI;i++){{ {c} x=({u}int64_t)I[i]; if({n1}(I[i])!=x) bad(\"{n1}\",I[i],0); \
                 if({} && {n2}(x)!=(uint64_t)({u}int64_t)x) bad(\"{n2}\",x,0); }}\n",
                if u == "u" { "x<18446744073709551616.0" } else { "x<9223372036854775808.0" }
            );
        }
    }
    func(&mut m, "widen", sig(&[Ty::F32], &[Ty::F64]), |b| {
        let x = b.param(0);
        let r = b.conv(FExt, x, Ty::F64);
        b.ret(&[r]);
    });
    func(&mut m, "narrow", sig(&[Ty::F64], &[Ty::F32]), |b| {
        let x = b.param(0);
        let r = b.conv(FTrunc, x, Ty::F32);
        b.ret(&[r]);
    });
    let c = format!(
        "{decls} double widen(float); float narrow(double);
        static double V[]={{0.0,-0.0,1,-1,0.1,1e300,-1e300,1e-310,3.5,INFINITY,-INFINITY,NAN,123456789.125}};
        static uint64_t I[]={{0,1,-1,1ull<<63,(1ull<<63)+1,(1ull<<63)+1024,(1ull<<63)+1025,(1ull<<53)+1,0x7fffffffffffffff,12345,-1025}};
        #define NI (int)(sizeof I/sizeof*I)
        #define FOR2(T) for(int i=0;i<13;i++)for(int j=0;j<13;j++) for(T a=V[i],b=V[j],*k=&a;k;k=0)
        static int fails; static int same(double a,double b){{ return a!=a?b!=b:a==b&&signbit(a)==signbit(b); }}
        static void bad(const char*f,double a,double b){{ if(fails++<20) printf(\"%s(%g,%g)\\n\",f,a,b); }}
        int main(){{ {checks} for(int i=0;i<13;i++){{ if(!same(widen(V[i]),(float)V[i])) bad(\"widen\",V[i],0);
          if(!same(narrow(V[i]),(float)V[i])) bad(\"narrow\",V[i],0); }} if(!fails) printf(\"ok\"); }}"
    );
    assert_eq!(run("floats", &m, &c), "ok");
}

/// Stack arguments, mixed classes, structs by value, function pointers and data relocations.
#[test]
fn calls_and_data() {
    let mut m = Module::default();
    let mut tys = vec![Ty::I64; 8];
    tys.extend([Ty::F64; 10]);
    let many = sig(&tys, &[Ty::F64, Ty::I64]);
    let c_many = m.declare("c_many", Linkage::Import);
    // Forwards its arguments reversed within each class, to a C function that weighs positions.
    func(&mut m, "forward", many.clone(), |b| {
        let p: Vec<_> = (0..18).map(|k| b.param(k)).collect();
        let args: Vec<_> = (0..8).rev().chain((8..18).rev()).map(|k| p[k]).collect();
        let r = b.call(Callee::Sym(c_many), many.clone(), &args);
        let hi = b.emit(Op::Hi(r), Ty::I64);
        b.ret(&[r, hi]);
    });
    let byval = Sig { params: vec![Param::Val(Ty::I32), Param::ByVal { size: 24, align: 8 }], rets: vec![Ty::I64] };
    let c_big = m.declare("c_big", Linkage::Import);
    func(&mut m, "pass_big", byval.clone(), |b| {
        let (k, p) = (b.param(0), b.param(1));
        let off = b.iconst(Ty::I64, 16);
        let q = b.bin(Add, p, off);
        let v = b.load(q, Ty::I64);
        let w = b.bin(Add, v, off);
        b.store(q, w);
        let r = b.call(Callee::Sym(c_big), byval.clone(), &[k, p]);
        b.ret(&[r]);
    });
    let inc = func(&mut m, "inc", sig(&[Ty::I64], &[Ty::I64]), |b| {
        let (x, one) = (b.param(0), b.iconst(Ty::I64, 1));
        let r = b.bin(Add, x, one);
        b.ret(&[r]);
    });
    let table = m.declare("table", Linkage::Local);
    m.define(
        table,
        Def::Data(Box::new(Data { bytes: vec![0; 16], align: 8, writable: false, tls: false, relocs: vec![DataReloc { at: 8, sym: inc, addend: 0 }] })),
    );
    func(&mut m, "through_table", sig(&[Ty::I64], &[Ty::I64]), |b| {
        let (x, t, eight) = (b.param(0), b.emit(Op::SymAddr(table), Ty::I64), b.iconst(Ty::I64, 8));
        let at = b.bin(Add, t, eight);
        let f = b.load(at, Ty::I64);
        let r = b.call(Callee::Ptr(f), sig(&[Ty::I64], &[Ty::I64]), &[x]);
        b.ret(&[r]);
    });
    func(&mut m, "inc_addr", sig(&[], &[Ty::I64]), |b| {
        let r = b.emit(Op::SymAddr(inc), Ty::I64);
        b.ret(&[r]);
    });
    let c = "
        typedef struct{double d;long l;} R; typedef struct{long a,b,c;} B;
        #define P long a,long b,long c,long d,long e,long f,long g,long h,double i,double j,double k,double l,double m,double n,double o,double p,double q,double r
        R c_many(P){ R x={i+2*j+3*k+4*l+5*m+6*n+7*o+8*p+9*q+10*r, a+2*b+3*c+4*d+5*e+6*f+7*g+8*h}; return x; }
        long c_big(int k,B b){ return k+b.a+10*b.b+100*b.c; }
        R forward(P); long pass_big(int,B); long through_table(long); long inc(long); void*inc_addr(void);
        int main(){ R x=forward(1,2,3,4,5,6,7,8,1,2,3,4,5,6,7,8,9,10), y=c_many(8,7,6,5,4,3,2,1,10,9,8,7,6,5,4,3,2,1);
          B b={1,2,3}; long r=pass_big(5,b);
          printf(\"%d %ld %ld %ld %d\", x.d==y.d&&x.l==y.l, r, b.c, through_table(41), inc_addr()==(void*)inc); }";
    assert_eq!(run("calls", &m, c), "1 1926 3 42 1");
}

#[test]
fn memory_and_control() {
    let mut m = Module::default();
    // An over-aligned buffer behind a frame large enough to need stack probes.
    func(&mut m, "buffers", sig(&[Ty::I64], &[Ty::I64, Ty::I64]), |b| {
        let n = b.param(0);
        let big = b.emit(Op::Alloca { size: 100_000, align: 64 }, Ty::I64);
        let copy = b.emit(Op::Alloca { size: 100_000, align: 1 }, Ty::I64);
        let byte = b.iconst(Ty::I8, 0x5a);
        b.effect(Op::MemSet { dst: big, byte, len: n });
        b.effect(Op::MemCopy { dst: copy, src: big, len: n });
        let k = b.iconst(Ty::I64, 99_992);
        let at = b.bin(Add, copy, k);
        let v = b.load(at, Ty::I64);
        let mask = b.iconst(Ty::I64, 63);
        let low = b.bin(And, big, mask);
        b.ret(&[v, low]);
    });
    func(&mut m, "pick", sig(&[Ty::I8], &[Ty::I32]), |b| {
        let x = b.param(0);
        let entry = b.at;
        let (one, two, join) = (b.f.new_block(), b.f.new_block(), b.f.new_block());
        let none = b.iconst(Ty::I32, 7);
        b.effect(Op::Switch { on: x, cases: [(1, one), (255, two)].into(), default: join });
        b.at = one;
        let a = b.iconst(Ty::I32, 10);
        b.br(join);
        b.at = two;
        let c = b.iconst(Ty::I32, 20);
        b.br(join);
        b.at = join;
        let r = b.emit(Op::Phi(vec![(entry, none), (one, a), (two, c)]), Ty::I32);
        b.ret(&[r]);
    });
    let c = "struct P{long a,b;}; struct P buffers(long); int pick(signed char);
        int main(){ struct P p=buffers(100000); printf(\"%lx %ld %d %d %d\",p.a,p.b,pick(1),pick(-1),pick(5)); }";
    assert_eq!(run("memory", &m, c), "5a5a5a5a5a5a5a5a 0 10 20 7");
}

#[test]
fn atomics_across_threads() {
    let mut m = Module::default();
    let ops = [
        ("Xchg", Rmw::Xchg),
        ("Add", Rmw::Add),
        ("Sub", Rmw::Sub),
        ("And", Rmw::And),
        ("Nand", Rmw::Nand),
        ("Or", Rmw::Or),
        ("Xor", Rmw::Xor),
        ("SMax", Rmw::SMax),
        ("SMin", Rmw::SMin),
        ("UMax", Rmw::UMax),
        ("UMin", Rmw::UMin),
    ];
    for (ty, w) in INTS {
        for (n, op) in ops {
            func(&mut m, &format!("a{n}{w}"), sig(&[Ty::I64, ty], &[ty]), |b| {
                let (ptr, val) = (b.param(0), b.param(1));
                let r = b.emit(Op::AtomicRmw { op, ptr, val }, ty);
                b.ret(&[r]);
            });
        }
        func(&mut m, &format!("cas{w}"), sig(&[Ty::I64, ty, ty], &[ty, Ty::I8]), |b| {
            let (ptr, expected, new) = (b.param(0), b.param(1), b.param(2));
            let r = b.emit(Op::CmpXchg { ptr, expected, new }, ty);
            let ok = b.emit(Op::Hi(r), Ty::I8);
            b.ret(&[r, ok]);
        });
    }
    let mut c = String::from("#include <pthread.h>\nstatic int fails;\n");
    let mut body = String::new();
    for (_, w) in INTS {
        for (n, want) in [
            ("Xchg", "b"),
            ("Add", "a+b"),
            ("Sub", "a-b"),
            ("And", "a&b"),
            ("Nand", "~(a&b)"),
            ("Or", "a|b"),
            ("Xor", "a^b"),
            ("SMax", "(s)a>(s)b?a:b"),
            ("SMin", "(s)a<(s)b?a:b"),
            ("UMax", "a>b?a:b"),
            ("UMin", "a<b?a:b"),
        ] {
            c += &format!("uint{w}_t a{n}{w}(uint{w}_t*,uint{w}_t);\n");
            body += &format!(
                "{{ typedef uint{w}_t u; typedef int{w}_t s; u V[]={{0,1,-1,5,(u)1<<({w}-1),77}}; for(int i=0;i<6;i++)for(int j=0;j<6;j++){{ \
                 u a=V[i],b=V[j],m[3]={{42,a,42}},o=a{n}{w}(m+1,b); if(o!=a||m[1]!=(u)({want})||m[0]!=42||m[2]!=42) fails++,printf(\"{n}{w} \"); }} }}\n"
            );
        }
        c += &format!("typedef struct{{uint64_t v;uint64_t ok;}} C{w}; C{w} cas{w}(uint{w}_t*,uint{w}_t,uint{w}_t);\n");
        body += &format!(
            "{{ uint{w}_t x=9; C{w} r=cas{w}(&x,9,-3), q=cas{w}(&x,9,4); if((uint{w}_t)r.v!=9||!(uint8_t)r.ok||(uint8_t)q.ok||\
             (uint{w}_t)q.v!=(uint{w}_t)-3||x!=(uint{w}_t)-3) fails++,printf(\"cas{w} \"); }}\n"
        );
    }
    c += &format!(
        "static uint32_t n; static uint64_t x; static void*work(void*p){{ for(int i=0;i<200000;i++){{ aAdd32(&n,1); aXor64(&x,i); }} return 0; }}
        int main(){{ {body} pthread_t t[4]; for(int i=0;i<4;i++) pthread_create(t+i,0,work,0); for(int i=0;i<4;i++) pthread_join(t[i],0);
        if(!fails) printf(\"ok %u %lu\",n,x); }}"
    );
    assert_eq!(run("atomics", &m, &c), "ok 800000 0");
}

/// i128 halves never split between registers and stack, and vectors travel in xmm registers.
#[test]
fn wide_values_and_thread_locals() {
    let mut m = Module::default();
    let halves = [Param::Lo128, Param::Hi128];
    let mut params = vec![Param::Val(Ty::I64); 5];
    params.extend(halves);
    params.push(Param::Val(Ty::I64));
    params.push(Param::Val(Ty::V128));
    let s = Sig { params, rets: vec![Ty::I64, Ty::I64] };
    let c_wide = m.declare("c_wide", Linkage::Import);
    func(&mut m, "wide", s.clone(), |b| {
        let p: Vec<_> = (0..9).map(|k| b.param(k)).collect();
        let r = b.call(Callee::Sym(c_wide), s.clone(), &p);
        let hi = b.emit(Op::Hi(r), Ty::I64);
        b.ret(&[r, hi]);
    });
    func(&mut m, "vec_id", sig(&[Ty::I64], &[Ty::V128]), |b| {
        let p = b.param(0);
        let v = b.load(p, Ty::V128);
        let t = b.emit(Op::Alloca { size: 16, align: 16 }, Ty::I64);
        b.store(t, v);
        let w = b.load(t, Ty::V128);
        b.ret(&[w]);
    });
    let tls = m.declare("counter", Linkage::Local);
    m.define(tls, Def::Data(Box::new(Data { bytes: vec![7, 0, 0, 0, 0, 0, 0, 0], align: 8, writable: true, tls: true, relocs: vec![] })));
    func(&mut m, "bump", sig(&[], &[Ty::I64]), |b| {
        let p = b.emit(Op::TlsAddr(tls), Ty::I64);
        let v = b.load(p, Ty::I64);
        let one = b.iconst(Ty::I64, 1);
        let w = b.bin(Add, v, one);
        b.store(p, w);
        b.ret(&[w]);
    });
    func(&mut m, "mulhi", sig(&[Ty::I64, Ty::I64], &[Ty::I64]), |b| {
        let (x, y) = (b.param(0), b.param(1));
        let r = b.bin(UMulHi, x, y);
        b.ret(&[r]);
    });
    let c = "#include <pthread.h>
        typedef __int128 T; typedef double V __attribute__((vector_size(16)));
        T c_wide(long a,long b,long c,long d,long e,T f,long g,V v){ return f*3+a+b+c+d+e+g*10+(long)v[0]+(long)v[1]; }
        T wide(long,long,long,long,long,T,long,V); V vec_id(void*); long bump(void); uint64_t mulhi(uint64_t,uint64_t);
        static void*th(void*p){ bump(); return (void*)bump(); }
        int main(){ T f=((T)5<<64)+9; V v={100,200}; T r=wide(1,2,3,4,5,f,6,v); T w=f*3+375; V x=vec_id(&v);
          void*t; pthread_t p; bump(); pthread_create(&p,0,th,0); pthread_join(p,&t);
          printf(\"%d %g %g %ld %ld %lx\",r==w,x[0],x[1],(long)t,bump(),mulhi(-1,-1)); }";
    assert_eq!(run("wide", &m, c), "1 100 200 9 9 fffffffffffffffe");
}
