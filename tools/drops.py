#!/usr/bin/env python3
"""Checks with random programs that ftlr destroys values in the same order as rustc, also when
something panics on the way.

    tools/drops.py [--programs N] [--seed N] [--jobs N] [--edition E] [--keep DIRECTORY]

Every program has many small functions that make values, pass them around and look at them. Each step
is printed. A function runs once to its end, and then again for each of its steps with a panic there.
What differs is shown with the source of the function. Needs `cargo ftlr setup` to have run.
"""
import argparse, concurrent.futures, os, random, re, subprocess, sys, tempfile

HEAD = """#![allow(warnings)]
use std::cell::Cell;
thread_local!(static LEFT: Cell<u32> = const { Cell::new(0) });
fn step() {
    let n = LEFT.get();
    if n == 0 { println!("  panic"); panic!() }
    LEFT.set(n - 1);
}
pub struct D(u32);
impl Drop for D { fn drop(&mut self) { println!("  drop {}", self.0); } }
fn d(n: u32) -> D { step(); println!("  new {n}"); D(n) }
impl D {
    fn r(&self) -> &D { step(); println!("  ref {}", self.0); self }
    fn m(&mut self) -> &mut D { step(); println!("  mut {}", self.0); self }
    fn t(&self) -> bool { step(); println!("  test {}", self.0); self.0 % 2 == 0 }
    fn n(&self) -> u32 { step(); println!("  number {}", self.0); self.0 }
    fn v(self) -> D { step(); println!("  move {}", self.0); self }
}
fn two(a: D, b: D) -> D { step(); println!("  two {} {}", a.0, b.0); if a.0 % 3 == 0 { b } else { a } }
fn both(a: &D, b: D) -> u32 { step(); println!("  both {} {}", a.0, b.0); a.0 + b.0 }
fn some(on: bool, a: D) -> Option<D> { step(); println!("  some {on}"); if on { Some(a) } else { None } }
fn number(n: u32) -> u32 { step(); println!("  is {n}"); n }
enum E { A(D), B(D, D), C { x: D, y: Option<D> }, N }
struct S { a: D, b: (D, D), c: Option<D> }
struct T { a: D, b: D }
impl Drop for T { fn drop(&mut self) { println!("  drop T {} {}", self.a.0, self.b.0); } }
impl std::ops::Add for D { type Output = D; fn add(self, o: D) -> D { step(); println!("  add {} {}", self.0, o.0); D(self.0 + o.0) } }
impl std::ops::AddAssign<D> for D { fn add_assign(&mut self, o: D) { step(); println!("  add to {} {}", self.0, o.0); self.0 += o.0; } }
impl std::ops::Index<u32> for S { type Output = D; fn index(&self, n: u32) -> &D { step(); if n % 2 == 0 { &self.a } else { &self.b.1 } } }
impl std::ops::Deref for T { type Target = D; fn deref(&self) -> &D { step(); println!("  deref"); &self.b } }
fn run(name: &str, f: fn() -> D) {
    println!("== {name}");
    LEFT.set(1000);
    drop(std::panic::catch_unwind(f));
    let used = 1000 - LEFT.get();
    for n in 0..used.min(80) {
        println!("== {name} {n}");
        LEFT.set(n);
        drop(std::panic::catch_unwind(f));
    }
}
"""


class Maker:
    def __init__(self, rand, edition):
        self.r, self.n, self.names, self.edition = rand, 0, 0, edition

    def number(self):
        self.n += 1
        return self.n

    def name(self, start="v"):
        self.names += 1
        return f"{start}{self.names}"

    def pick(self, *all):
        """One of several (weight, function) pairs."""
        return self.r.choices([a[1] for a in all], [a[0] for a in all])[0]()

    # Expressions. `env` has the variables of type D that may be moved, and `fixed` those that may only
    # be looked at. What is moved is taken out of `env`.

    def ways(self, env, *parts):
        """Parts of which only one runs: a variable that one of them moves is gone after all."""
        out, left = [], None
        for p in parts:
            own = list(env)
            out.append(p(own))
            left = set(own) if left is None else left & set(own)
        env[:] = [v for v in env if v in left]
        return out

    def seen(self, env, fixed):
        return [*env, *fixed]

    def D(self, k, env, fixed):
        if k <= 0:
            if env and self.r.random() < 0.3:
                return env.pop(self.r.randrange(len(env)))
            return f"d({self.number()})"
        k -= 1
        d = lambda: self.D(k, env, fixed)
        inner = lambda: self.D(k, [], self.seen(env, fixed))

        def if_():
            c = self.B(k, env, fixed)
            a, b = self.ways(env, lambda e: self.block(k, e, fixed), lambda e: self.block(k, e, fixed))
            return f"if {c} {a} else {b}"

        def if_let():
            x = self.name()
            o = self.O(k, env, fixed)
            more = f" && {self.B(k, [], [*self.seen(env, fixed), x])}" if self.edition == "2024" and self.r.random() < 0.5 else ""
            a, b = self.ways(env, lambda e: self.block(k, [*e, x], fixed), lambda e: self.block(k, e, fixed))
            return f"if let Some({x}) = {o}{more} {a} else {b}"

        def match_e():
            x, y, z, w = (self.name() for _ in range(4))
            on = self.E(k, env, fixed)
            guard = f" if {self.B(k, [], [*self.seen(env, fixed), x])}" if self.r.random() < 0.5 else ""
            arms = self.ways(env, lambda e: self.D(k, [*e, x], fixed), lambda e: self.D(k, [*e, x], fixed), lambda e: self.D(k, [*e, y, z], fixed), lambda e: self.D(k, [*e, w], fixed), lambda e: self.D(k, e, fixed))
            second = self.r.choice([f"E::B({y}, {z})", f"E::B(ref {y}0, {z})"])
            if "ref" in second:
                arms[2] = f"{{ {y}0.n(); {z} }}"
            return f"match {on} {{ E::A({x}){guard} => {arms[0]}, E::A({x}) => {arms[1]}, {second} => {arms[2]}, E::C {{ x: {w}, .. }} => {arms[3]}, E::N => {arms[4]} }}"

        def match_d():
            x = self.name()
            on = d()
            a = self.D(k, [x], self.seen(env, fixed))
            return f"match {on} {{ {x} if {self.B(k, [], [*self.seen(env, fixed), x])} => {a}, {x} => {x} }}"

        def labeled():
            l = self.name("'l")
            stop = f"if {self.B(k, env, fixed)} {{ break {l} {inner()}; }}"
            return f"{l}: {{ {stop} {self.statements(k, env2 := [], self.seen(env, fixed))} {self.D(k, env2, self.seen(env, fixed))} }}"

        def loop():
            i, l = self.name("i"), self.name("'l")
            body = self.statements(k, [], self.seen(env, fixed))
            return f"{{ let mut {i} = 0; {l}: loop {{ {i} += 1; {body} if {i} == 2 {{ break {l} {inner()}; }} if {self.B(k, [], self.seen(env, fixed))} {{ continue; }} {self.name('_e')[:0]}let _x = {inner()}; }} }}"

        def question():
            return f"(|| -> Option<D> {{ let r = two({self.O(k, [], self.seen(env, fixed))}?, {inner()}); Some({self.r.choice(['r', 'two(r, ' + self.O(k, [], self.seen(env, fixed)) + '?)'])}) }})().unwrap_or(D(0))"

        def closure():
            x = self.name()
            return f"(|{x}: D| {self.D(k, [x], self.seen(env, fixed))})({d()})"

        def captures():
            if not env:
                return d()
            v = env.pop(self.r.randrange(len(env)))
            f = self.name("f")
            return f"{{ let {f} = move || {self.D(k, [v], [])}; {self.r.choice(['', self.statement(k, env, fixed)])} {f}() }}"

        def replace():
            x = self.name()
            return f"{{ let mut {x} = {d()}; let o = std::mem::replace({x}.m(), {inner()}); {self.r.choice(['o', x])} }}"

        return self.pick(
            (3, lambda: self.D(0, env, fixed)), (2, lambda: f"{d()}.v()"), (2, lambda: f"two({d()}, {d()})"),
            (1, lambda: f"({d()} + {d()})"), (3, lambda: self.block(k, env, fixed)), (2, lambda: f"({if_()})"), (2, lambda: f"({if_let()})"),
            (3, lambda: f"({match_e()})"), (1, lambda: f"({match_d()})"), (1, lambda: f"({labeled()})"), (1, loop), (2, question), (1, closure), (2, captures), (1, replace),
            (1, lambda: f"{self.S(k, env, fixed)}.{self.r.choice(['a', 'b.0', 'b.1'])}"), (1, lambda: f"({d()}, {d()}).{self.r.randrange(2)}"), (1, lambda: f"*Box::new({d()})"),
            (1, lambda: f"[{d()}, {d()}].into_iter().{self.r.choice(['next', 'last'])}().unwrap()"), (1, lambda: f"{self.O(k, env, fixed)}.unwrap_or_else(|| {inner()})"),
            (1, lambda: f"vec![{d()}, {d()}].swap_remove({self.r.randrange(2)})"))

    def O(self, k, env, fixed):
        k -= 1
        return self.pick(
            (3, lambda: f"some({self.B(k, env, fixed)}, {self.D(k, env, fixed)})"), (2, lambda: f"Some({self.D(k, env, fixed)})"),
            (1, lambda: f"{self.S(k, env, fixed)}.c"), (1, lambda: f"Some({self.D(k, env, fixed)}).filter(|x| x.t())"))

    def E(self, k, env, fixed):
        k -= 1
        d = lambda: self.D(k, env, fixed)
        return self.pick(
            (2, lambda: f"E::A({d()})"), (2, lambda: f"E::B({d()}, {d()})"), (2, lambda: f"(E::C {{ y: {self.O(k, env, fixed)}, x: {d()} }})"),
            (1, lambda: "E::N"), (1, lambda: f"(if {self.B(k, env, fixed)} {{ E::A({self.D(k, [], self.seen(env, fixed))}) }} else {{ E::N }})"))

    def S(self, k, env, fixed):
        k -= 1
        parts = [lambda: f"a: {self.D(k, env, fixed)}", lambda: f"b: ({self.D(k, env, fixed)}, {self.D(k, env, fixed)})", lambda: f"c: {self.O(k, env, fixed)}"]
        self.r.shuffle(parts)
        return f"(S {{ {', '.join(p() for p in parts)} }})"

    def R(self, k, env, fixed):
        """A place that can be looked at."""
        all = self.seen(env, fixed)
        k -= 1
        d = lambda: self.D(k, [], all)
        return self.pick(
            (4 if all else 0, lambda: self.r.choice(all)), (2, d), (1, lambda: f"{self.S(k, [], all)}[{self.U(k, [], all)}]"),
            (1, lambda: f"(*T {{ a: {d()}, b: {d()} }})"), (1, lambda: f"(&{d()})"), (1, lambda: f"{self.S(k, [], all)}.b.1"),
            (1, lambda: f"[{d()}, {d()}][{self.U(k, [], all)} as usize % 2]"), (1, lambda: f"Box::new({d()})"))

    def B(self, k, env, fixed):
        if k <= 0:
            return f"{self.R(0, env, fixed)}.t()"
        k -= 1
        b = lambda: self.B(k, [], self.seen(env, fixed))
        return self.pick(
            (3, lambda: f"{self.R(k, env, fixed)}.t()"), (2, lambda: f"({b()} && {b()})"), (2, lambda: f"({b()} || {b()})"), (1, lambda: f"!{b()}"),
            (1, lambda: f"({self.U(k, env, fixed)} < {self.U(k, env, fixed)})"), (1, lambda: f"matches!({self.E(k, [], self.seen(env, fixed))}, E::A(ref x) if x.t())"),
            (1, lambda: f"{{ {self.statements(k, [], self.seen(env, fixed))} {b()} }}"), (1, lambda: f"{self.O(k, [], self.seen(env, fixed))}.is_some()"))

    def U(self, k, env, fixed):
        if k <= 0:
            return f"number({self.number()})"
        k -= 1
        return self.pick(
            (1, lambda: self.U(0, env, fixed)), (3, lambda: f"{self.R(k, env, fixed)}.r().n()"),
            (1, lambda: f"both(&{self.R(k, [], self.seen(env, fixed))}, {self.D(k, [], self.seen(env, fixed))})"),
            (1, lambda: f"({self.U(k, env, fixed)} + {self.U(k, env, fixed)})"),
            (1, lambda: f"{{ {self.statements(k, own := [], self.seen(env, fixed))} {self.R(k, own, self.seen(env, fixed))}.r().n() }}"),
            (1, lambda: f"match {self.R(k, [], self.seen(env, fixed))}.r().n() {{ 0 => 1, n if {self.B(k, [], self.seen(env, fixed))} => n, n => n + 1 }}"))

    # Statements.

    def block(self, k, env, fixed):
        # Those from outside may be moved here, too.
        own = list(env)
        s = self.statements(k, own, fixed)
        e = self.D(k, own, fixed)
        env[:] = [v for v in env if v in own]
        return f"{{ {s} {e} }}"

    def statements(self, k, env, fixed):
        return " ".join(self.statement(k, env, fixed) for _ in range(self.r.choice([0, 1, 1, 2, 3])))

    def statement(self, k, env, fixed):
        if k <= 0:
            return f"d({self.number()});"
        k -= 1
        d = lambda: self.D(k, env, fixed)

        def let(pattern, value):
            v = value()
            names = [self.name() for _ in range(pattern.count("@"))]
            for n in names:
                pattern = pattern.replace("@", n, 1)
            env.extend(names)
            return f"let {pattern} = {v};"

        def extended():
            x = self.name()
            v = self.pick((1, lambda: f"&{d()}"), (1, lambda: f"&({d()}, {d()}).0"), (1, lambda: f"Some(&{d()}).unwrap()"), (1, lambda: f"&{self.S(k, env, fixed)}.b.1"), (1, lambda: f"&{{ {self.statement(k, [], self.seen(env, fixed))} {self.D(k, [], self.seen(env, fixed))} }}"))
            if v.startswith("Some"):
                v = v.replace("Some(", "(").replace(").unwrap()", ")")
            return f"let {x} = {v}; {x}.n();"

        def assign():
            x = self.name()
            first = d()
            second = self.D(k, [], self.seen(env, fixed))
            env.append(x)
            return self.r.choice([f"let mut {x} = {first}; {x} = {second};", f"let mut {x} = {first}; {x} += {second};", f"let {x}; {x} = {first};", f"let mut {x}; if {self.B(k, [], [v for v in self.seen(env, fixed) if v != x])} {{ {x} = {first}; }} else {{ {x} = {second}; }}"])

        def else_():
            x = self.name()
            o = self.O(k, env, fixed)
            other = self.D(k, list(env), fixed)
            env.append(x)
            return f"let Some({x}) = {o} else {{ return {other}; }};"

        def moved_if():
            if not env:
                return f"{d()};"
            v = env.pop(self.r.randrange(len(env)))
            c = self.B(k, [], [*self.seen(env, fixed), v])
            return f"if {c} {{ {self.r.choice(['drop(' + v + ');', v + '.v();', 'let _y = ' + v + ';', '_ = ' + v + ';'])} }}"

        def part():
            x = self.name("s")
            s = self.S(k, env, fixed)
            y = self.name()
            how = self.r.choice([f"let {y} = {x}.a;", f"let {y} = {x}.b.1;", f"if {self.B(k, [], self.seen(env, fixed))} {{ drop({x}.b.0); }} let {y} = {x}.a;", f"let S {{ b: ({y}, _), .. }} = {x};", f"let S {{ a: ref {y}0, .. }} = {x}; let {y} = d({self.number()});"])
            env.append(y)
            return f"let {x} = {s}; {how}"

        def for_():
            x = self.name()
            body = self.statements(k, [x], self.seen(env, fixed))
            stop = self.r.choice(["", f"if {self.B(k, [], self.seen(env, fixed))} {{ break; }}", f"if {self.B(k, [], self.seen(env, fixed))} {{ continue; }}"])
            return f"for {x} in [{d()}, {d()}] {{ {stop} {body} }}"

        def while_():
            i = self.name("i")
            return f"let mut {i} = 0; while {i} < 2 && {self.B(k, [], self.seen(env, fixed))} {{ {i} += 1; {self.statements(k, [], self.seen(env, fixed))} }}"

        return self.pick(
            (4, lambda: let("@", d)), (1, lambda: f"let _ = {d()};"), (1, lambda: f"_ = {d()};"), (1, lambda: f"{d()};"), (2, extended), (2, assign), (2, else_), (3, moved_if), (2, part),
            (1, lambda: let("(@, _)", lambda: f"({d()}, {d()})")), (1, lambda: let("(@, @)", lambda: f"({d()}, {d()})")), (1, lambda: let("S { a: @, c: _, .. }", lambda: self.S(k, env, fixed))),
            (1, for_), (1, while_), (1, lambda: f"let _n = {self.U(k, env, fixed)};"), (1, lambda: f"{self.U(k, env, fixed)};"),
            (1, lambda: f"let _t = T {{ a: {d()}, b: {d()} }};"), (1, lambda: f"if {self.B(k, env, fixed)} {{ return {self.D(k, list(env), fixed)}; }}"),
            (1, lambda: f"let _b: Box<dyn Fn() -> u32> = {{ let c = {d()}; Box::new(move || c.0) }};"))

    def function(self, k):
        self.n = self.names = 0
        return f"fn f{k}() -> D {self.block(self.r.choice([2, 3, 3, 4]), [], [])}\n"


def outputs(program):
    r = subprocess.run([program], stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, timeout=60)
    parts = re.split(r"^== ", r.stdout.decode(errors="replace"), flags=re.M)[1:]
    return {p.split("\n", 1)[0]: p.split("\n", 1)[1] for p in parts}, r.returncode


def test(seed, edition, where, functions, whole, worse):
    maker = Maker(random.Random(seed), edition)
    head = HEAD.replace('println!("  drop {}", self.0);', 'println!("  drop {}", self.0); if !std::thread::panicking() { step(); }') if worse else HEAD
    base = os.path.join(where, f"p{seed}_{edition}")
    sources, quiet = [], dict(stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, errors="replace")
    all = [f for f in (maker.function(k) for k in range(functions * 2)) if len(f) < 6000][:functions]
    # rustc says which functions the borrow checker does not accept.
    for _ in range(12):
        calls = "".join(f'    run("{n}", {n});\n' for n in (f.split("(")[0][3:] for f in all))
        text = head + "".join(all) + "fn main() {\n    std::panic::set_hook(Box::new(|_| {}));\n" + calls + "}\n"
        with open(base + ".rs", "w") as f:
            f.write(text)
        r = subprocess.run(["rustc", "--edition", edition, "-A", "warnings", "--error-format=short", "-o", base + ".rustc", base + ".rs"], **quiet)
        if r.returncode == 0:
            break
        first = HEAD.count("\n") + 1
        bad = {int(l) - first for l in re.findall(r"\.rs:(\d+):\d+: error", r.stdout)}
        if not bad:
            return seed, len(all), [("rustc", r.stdout[-600:])]
        all = [f for k, f in enumerate(all) if k not in bad]
    else:
        return seed, 0, [("rustc", "too many wrong functions")]
    r = subprocess.run([os.environ.get("FTLR", "ftlr"), os.environ["FTLR_LIBRARY"], base + ".rs", base + ".o"], env=dict(os.environ, FTL_VERIFY="1", FTL_STRICT="1", FTL_EDITION=edition), **quiet)
    if r.returncode == 0:
        r = subprocess.run(["cc", "-o", base + ".ftlr", base + ".o", "-lgcc_s", "-lm"], **quiet)
    if r.returncode != 0:
        return seed, len(all), [("ftlr", "\n".join(l for l in r.stdout.split("\n") if not l.startswith("library"))[:1500])]
    (good, a), (own, b) = outputs(base + ".rustc"), outputs(base + ".ftlr")
    wrong, seen = [], set()
    for name, text in good.items():
        f = name.split(" ")[0]
        if own.get(name) != text and f not in seen and not (whole and " " in name):
            seen.add(f)
            source = next(s for s in all if s.startswith(f"fn {f}("))
            wrong.append((name, source + "--- rustc\n" + text + "--- ftlr\n" + str(own.get(name))))
    if a != b and not wrong:
        wrong.append(("end", f"exit {a} and {b}"))
    if not wrong:
        for end in (".rs", ".rustc", ".ftlr", ".o"):
            os.remove(base + end)
    return seed, len(all), wrong


def side_by_side(text):
    """What rustc's program prints next to what ftlr's does, from shortly before they differ."""
    source, _, rest = text.partition("--- rustc\n")
    a, _, b = (p.rstrip("\n").split("\n") if p is not None else None for p in rest.partition("--- ftlr\n"))
    if not rest:
        return text
    first = next((k for k in range(max(len(a), len(b))) if a[k : k + 1] != b[k : k + 1]), 0)
    end = lambda l, k: l[k].strip() if k < len(l) else ""
    lines = [f"{end(a, k):20} {end(b, k)}" for k in range(max(0, first - 3), min(max(len(a), len(b)), first + 12))]
    return f"{source}  .. {'rustc':16} ftlr\n" + "\n".join("  " + l for l in lines)


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--programs", type=int, default=40)
    p.add_argument("--functions", type=int, default=40)
    p.add_argument("--seed", type=int, default=1)
    p.add_argument("--jobs", type=int, default=4)
    p.add_argument("--edition", choices=["2018", "2021", "2024"], help="only this one, instead of 2021 and 2024 in turns")
    p.add_argument("--keep", help="where the programs go that differ")
    p.add_argument("--worse", action="store_true", help="destructors panic, too")
    p.add_argument("--whole", action="store_true", help="look only at runs without a panic")
    p.add_argument("--show", type=int, default=4, help="how many differences to show")
    a = p.parse_args()
    where = a.keep or tempfile.mkdtemp(prefix="drops-")
    os.makedirs(where, exist_ok=True)
    count = wrong = shown = 0
    with concurrent.futures.ThreadPoolExecutor(a.jobs) as pool:
        jobs = [pool.submit(test, s, a.edition or ("2024" if s % 2 else "2021"), where, a.functions, a.whole, a.worse) for s in range(a.seed, a.seed + a.programs)]
        for j in concurrent.futures.as_completed(jobs):
            seed, n, bad = j.result()
            count += n
            wrong += len(bad)
            for name, text in sorted(bad, key=lambda b: len(b[1])):
                if shown < a.show:
                    shown += 1
                    print(f"seed {seed}, {name}:\n{side_by_side(text)}\n")
    print(f"{count} functions, {wrong} differ")
    sys.exit(wrong > 0)


main()
