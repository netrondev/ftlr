#!/usr/bin/env python3
"""Checks with random functions that ftlr's optimizer decides tests of numbers as rustc does.

    tools/lengths.py [--programs N] [--functions N] [--seed N] [--jobs N] [--keep DIRECTORY]

The functions add to numbers and compare them, as code does that takes parts of a slice. Each one runs
on all pairs of numbers at the edges of its type and of the constants in it. Needs `cargo ftlr setup` to have
run, and FTLR_LIBRARY, the directory `library` of what that made.
"""
import argparse, concurrent.futures, os, random, subprocess, sys, tempfile

BITS = {"u8": 8, "u16": 16, "u32": 32, "u64": 64, "usize": 64, "i32": 31, "i64": 63}
HEAD = """#![allow(warnings)]
macro_rules! each {
    ($f:ident, $t:ident) => {{
        let mut all = 0u64;
        let edges = [
            0, 1, 2, 3, 6, 7, 8, 9, 10, 15, 16, 17, 30, 31, 32, 33, 34, 100, 113, $t::MAX, $t::MAX - 1, $t::MAX - 7, $t::MAX - 8,
            $t::MAX - 9, $t::MAX - 31, $t::MAX / 2, $t::MAX / 2 + 1, $t::MAX / 2 + 2, $t::MAX / 2 - 7, $t::MIN, $t::MIN + 1,
        ];
        for x in edges {
            for y in edges {
                let r = std::hint::black_box($f)(std::hint::black_box(x), std::hint::black_box(y));
                all = all.rotate_left(7).wrapping_mul(0x9E3779B97F4A7C15) ^ r;
            }
        }
        println!("{} {all:x}", stringify!($f));
    }};
}
"""


class Maker:
    def __init__(self, r):
        self.r, self.type, self.names, self.n = r, "", [], 0

    def constant(self):
        b = BITS[self.type]
        return f"{self.r.choice([0, 1, 2, 3, 7, 8, 9, 16, 31, 32, 2**b - 1, 2**b - 8, 2 ** (b - 1), 2 ** (b - 1) - 1, self.r.randrange(2**b)])}{self.type}"

    def value(self, depth):
        r, c = self.r, self.r.random()
        if depth == 0 or c < 0.25:
            return r.choice(self.names)
        x, change = self.value(depth - 1), r.choice(["wrapping_add", "wrapping_sub"])
        if c < 0.75:
            return f"{x}.{change}({self.constant()})"
        if c < 0.85:
            return f"{x}.{change}({self.value(depth - 1)})"
        if c < 0.93:
            return f"{x}.{r.choice(['min', 'max'])}({self.constant()})"
        return f"({x} & {self.constant()})"

    def test(self):
        r = self.r
        t = f"{self.value(1)} {r.choice(['<', '<=', '>', '>=', '<', '<=', '>', '>=', '==', '!='])} {self.value(2) if r.random() < 0.45 else self.constant()}"
        return t if r.random() > 0.15 else f"({t}) {r.choice(['&&', '||'])} {self.value(1)} {r.choice(['<', '>='])} {self.constant()}"

    def block(self, depth):
        r, out, outside = self.r, [], len(self.names)
        for _ in range(r.randrange(1, 4)):
            c = r.random()
            self.n += 1
            if c < 0.35:
                out.append(f"let v{self.n} = {self.value(2)};")
                self.names.append(f"v{self.n}")
            elif c < 0.8 and depth:
                out.append(f"if {self.test()} {{ {self.block(depth - 1)} }}" + (f" else {{ {self.block(depth - 1)} }}" if r.random() < 0.5 else ""))
            else:
                out.append(f"h = h.wrapping_mul(31).wrapping_add({self.value(2)} as u64 ^ {self.n});")
        if r.random() < 0.5:
            out.append(f"if {self.test()} {{ h ^= {r.randrange(2**30)}; }}")
        del self.names[outside:]
        return " ".join(out)

    def function(self, k):
        self.type, self.names, self.n = self.r.choice(list(BITS)), ["x", "y"], 0
        return f"fn f{k}(x: {self.type}, y: {self.type}) -> u64 {{ let mut h = 0u64; {self.block(4)} h }}", f"each!(f{k}, {self.type});"


def test(seed, functions, where):
    maker = Maker(random.Random(seed))
    all = [maker.function(k) for k in range(functions)]
    base = os.path.join(where, f"l{seed}")
    with open(base + ".rs", "w") as f:
        f.write(HEAD + "".join(f"#[inline(never)]\n{x[0]}\n" for x in all) + "fn main() {\n" + "".join(f"    {x[1]}\n" for x in all) + "}\n")
    library = os.environ["FTLR_LIBRARY"]
    out = []
    for name, commands in {
        "rustc": [["rustc", "-O", "--edition", "2024", "-o", base + ".rustc", base + ".rs"]],
        "ftlr": [[os.environ.get("FTLR", "ftlr"), library, base + ".rs", base + ".o"], ["cc", "-o", base + ".ftlr", base + ".o", "-lgcc_s", "-lm"]],
    }.items():
        for c in commands:
            r = subprocess.run(c, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, errors="replace")
            if r.returncode != 0:
                return seed, len(all), [f"seed {seed}, {name}: {r.stdout[-800:]}"]
        out.append(subprocess.run([f"{base}.{name}"], stdout=subprocess.PIPE, text=True, errors="replace").stdout.split("\n"))
    wrong = [f"seed {seed}: {all[k][0]}" for k in range(len(all)) if out[0][k : k + 1] != out[1][k : k + 1]]
    if not wrong:
        for end in (".rs", ".rustc", ".ftlr", ".o"):
            os.remove(base + end)
    return seed, len(all), wrong


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--programs", type=int, default=40)
    p.add_argument("--functions", type=int, default=150)
    p.add_argument("--seed", type=int, default=1)
    p.add_argument("--jobs", type=int, default=4)
    p.add_argument("--keep", help="where the programs go that differ")
    a = p.parse_args()
    where = a.keep or tempfile.mkdtemp(prefix="lengths-")
    os.makedirs(where, exist_ok=True)
    count, wrong = 0, []
    with concurrent.futures.ThreadPoolExecutor(a.jobs) as pool:
        for _, n, bad in pool.map(lambda s: test(s, a.functions, where), range(a.seed, a.seed + a.programs)):
            count += n
            wrong += bad
    for w in sorted(wrong, key=len)[:4]:
        print(w + "\n")
    print(f"{count} functions, {len(wrong)} differ")
    sys.exit(bool(wrong))


main()
