#!/usr/bin/env python3
"""Runs rustc's own `run-pass` tests with ftlr: each is a program that checks itself.

    tools/ui.py LIBRARY-RECORDS RUST/tests/ui WORK-DIR [-j JOBS] [-k PART/COUNT] [--unstable] [FILTER...]

FTL_IMAGE as for ftlr. Writes WORK-DIR/results.tsv: test, result, first problem.
"""
import argparse, collections, concurrent.futures, os, re, resource, shutil, subprocess, sys, time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
p = argparse.ArgumentParser()
p.add_argument("library"); p.add_argument("tests"); p.add_argument("work")
p.add_argument("filter", nargs="*")
p.add_argument("-j", type=int, default=5)
p.add_argument("-k", default="0/1", help="only every COUNTth test, from PART")
p.add_argument("--unstable", action="store_true", help="also tests that use #![feature]")
a = p.parse_args()
tests, work = Path(a.tests).resolve(), Path(a.work).resolve()
work.mkdir(parents=True, exist_ok=True)
FTLR, LLD = ROOT / "target/release/ftlr", ROOT / ".toolchain/lib/rustlib/x86_64-unknown-linux-gnu/bin/gcc-ld"
# What needs more than one file, flags, another platform, or unwinding.
SKIP = re.compile(r"^//@ *(?:\[[^]]*\] *)?(aux-|proc-macro|revisions|compile-flags|only-(?!linux|x86_64|unix|64bit)|"
                  r"ignore-(linux|x86_64|gnu|64bit|unix|test)\b|rustc-env|unset-rustc-env|exec-env|needs-sanitizer|needs-profiler|run-flags|known-bug|incremental)", re.M)


def pick():
    skipped = collections.Counter()
    out = []
    # Directories with files that belong to other tests, which rustc's runner leaves out, too.
    parts = {d.parent for d in tests.rglob("compiletest-ignore-dir")}
    for f in sorted(tests.rglob("*.rs")):
        if parts.intersection(f.parents):
            continue
        text = f.read_text(errors="replace")
        if not re.search(r"^//@ *run-pass", text, re.M):
            continue
        name = str(f.relative_to(tests))
        if a.filter and not any(x in name for x in a.filter):
            continue
        m = SKIP.search(text)
        if m:
            skipped[m[1]] += 1
        elif "#![feature" in text and not a.unstable:
            skipped["feature"] += 1
        else:
            e = re.search(r"^//@ *edition: *(\d+)", text, re.M)
            out.append((f, name, e[1] if e else "2015"))
    return out, skipped


# C functions that some of the tests call.
helpers = work / "helpers.o"
subprocess.run(["cc", "-w", "-c", "-o", helpers, tests.parent / "auxiliary/rust_test_helpers.c"], check=True)


def limits():
    resource.setrlimit(resource.RLIMIT_CORE, (0, 0))


def one(t):
    f, name, edition = t
    d = work / name.replace("/", "+")[:-3]
    shutil.rmtree(d, ignore_errors=True)
    d.mkdir()
    env = dict(os.environ, FTL_EDITION=edition, FTL_MEMORY="1.5", FTL_WHERE="1", RUST_TEST_TMPDIR=str(d), PATH=f'{ROOT}/.toolchain/bin:{os.environ["PATH"]}')
    def run(what, cmd, seconds, cwd):
        try:
            r = subprocess.run(cmd, env=env, cwd=cwd, stdin=subprocess.DEVNULL, capture_output=True, timeout=seconds, preexec_fn=limits)
        except subprocess.TimeoutExpired:
            return None, "timeout"
        text = (r.stdout + b"\n" + r.stderr).decode(errors="replace")
        (d / what).write_text(text)
        return r, text
    r, log = run("compile", [FTLR, a.library, f, d / "o"], 20, f.parent)
    problems = [l.strip() for l in log.split("\n") if l.strip() and not l.startswith(("library ", "the library", "link ", "object "))]
    first = next((l for l in problems if "a body that is not right: a bound" not in l), problems[0] if problems else "")
    if r is None or r.returncode or not (d / "o").exists():
        panic = next((l for l in problems if "panicked at" in l), None)
        k = problems.index(panic) if panic else 0
        return name, "no object", " ".join(problems[k:k + 2]) if panic else log if r is None else first
    r, log = run("link", ["cc", "-o", d / "x", d / "o", *d.glob("o.*.o"), helpers, "-lgcc_s", "-lm", f"-B{LLD}", "-fuse-ld=lld"], 20, d)
    if r is None or r.returncode:
        return name, "no link", next((l for l in log.split("\n") if "undefined" in l), log.strip()[:150])
    r, log = run("run", [d / "x"], 10, d)
    if r is None or r.returncode:
        lines = [l.strip() for l in log.split("\n") if l.strip()]
        at = next((k for k, l in enumerate(lines) if "panicked at" in l), 0)
        said = " ".join(lines[at + ("panicked at" in log):][:2])
        return name, "wrong", f'{"timeout" if r is None else r.returncode}: {first or said}'
    want = f.with_suffix(".run.stdout")
    if want.exists() and want.read_bytes() != r.stdout:
        return name, "wrong", "other output"
    for x in (d / "o", d / "x", *d.glob("o.*.o")):
        x.unlink()
    return name, "pass with problems" if problems else "pass", first


start = time.time()
all_, skipped = pick()
part, count = map(int, a.k.split("/"))
all_ = all_[part::count]
with concurrent.futures.ThreadPoolExecutor(a.j) as pool:
    results = list(pool.map(one, all_))
(work / "results.tsv").write_text("".join("\t".join(x.replace("\t", " ").replace("\n", " ") for x in r) + "\n" for r in results))
print(f"{len(results)} tests in {time.time() - start:.0f} s:", ", ".join(f"{n} {k}" for k, n in collections.Counter(r[1] for r in results).most_common()))
print("not run:", ", ".join(f"{n} {k}" for k, n in skipped.most_common()))
