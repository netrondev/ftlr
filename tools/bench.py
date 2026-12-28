#!/usr/bin/env python3
"""Times clean builds of a package with rustc and with ftlr, in turns.

    tools/bench.py DIRECTORY [--rounds N] [--cores N] [--change FILE] [-- CARGO OPTIONS]

Each round builds the package from nothing three times: `cargo build`, `cargo build --release` and
`cargo ftlr build`. Printed are the median, the fastest and the slowest of the rounds, and the CPU
time. With `--change FILE`, a line is added to that file after each build and the build is timed again,
twice. ftlr prepares for changes in the background after a build; the next change comes when that is
done. The file gets its old content back. `--cores N` allows only that many cores.

Dependencies are downloaded before the first round, and what is built goes to a directory that is
removed afterwards (in $TMPDIR if that is set, otherwise in DIRECTORY/target).
"""
import argparse, fcntl, glob, os, resource, shutil, statistics, subprocess, sys, tempfile, time

KINDS = {"rustc, debug": ["build"], "rustc, release": ["build", "--release"], "ftlr": ["ftlr", "build"]}


def run(command, where, env, cores):
    before = resource.getrusage(resource.RUSAGE_CHILDREN)
    start = time.time()
    limit = (lambda: os.sched_setaffinity(0, sorted(os.sched_getaffinity(0))[:cores])) if cores else None
    done = subprocess.run(["cargo", *command], cwd=where, env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, preexec_fn=limit)
    wall = time.time() - start
    after = resource.getrusage(resource.RUSAGE_CHILDREN)
    if done.returncode != 0:
        sys.exit(f"cargo {' '.join(command)} failed:\n{done.stdout[-3000:]}")
    return wall, after.ru_utime + after.ru_stime - before.ru_utime - before.ru_stime


def settle(target):
    """Waits until ftlr is done with what it does in the background."""
    for lock in glob.glob(f"{target}/ftlr/*/incremental/*.ftlr/image-*.lock"):
        with open(lock) as f:
            fcntl.flock(f, fcntl.LOCK_EX)


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("directory")
    p.add_argument("--rounds", type=int, default=5)
    p.add_argument("--cores", type=int)
    p.add_argument("--change", metavar="FILE")
    p.add_argument("--only", help="kinds to time, separated by commas: debug, release, ftlr")
    p.add_argument("cargo", nargs="*", help="options for every cargo command, after `--`")
    a = p.parse_args()
    where = os.path.abspath(a.directory)
    kinds = {k: v for k, v in KINDS.items() if not a.only or k.split(", ")[-1] in a.only.split(",")}
    subprocess.run(["cargo", "fetch"], cwd=where, check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    subprocess.run(["cargo", "ftlr", "setup"], check=True)
    times = {(k, part): [] for k in kinds for part in ("clean", "1st change", "next change")}
    base = os.environ.get("TMPDIR") or os.path.join(where, "target")
    os.makedirs(base, exist_ok=True)
    for r in range(a.rounds):
        for k, command in kinds.items():
            with tempfile.TemporaryDirectory(prefix="bench-", dir=base) as target:
                env = dict(os.environ, CARGO_TARGET_DIR=target, CARGO_TERM_COLOR="never")
                command = [*command, *a.cargo]
                times[k, "clean"].append(run(command, where, env, a.cores))
                settle(target)
                if a.change:
                    file = os.path.join(where, a.change)
                    old = open(file).read()
                    try:
                        for n, part in enumerate(["1st change", "next change"]):
                            open(file, "a").write(f"\n#[allow(dead_code)]\nfn bench_{r}_{n}() {{}}\n")
                            times[k, part].append(run(command, where, env, a.cores))
                            settle(target)
                    finally:
                        open(file, "w").write(old)
        print(f"round {r + 1} of {a.rounds} done", file=sys.stderr)
    print(f"{'':26}{'wall time, s':>14}{'fastest':>10}{'slowest':>10}{'CPU, s':>10}")
    for (k, part), all in times.items():
        if all:
            wall, cpu = [t[0] for t in all], [t[1] for t in all]
            print(f"{k + ' (' + part + ')':26}{statistics.median(wall):14.2f}{min(wall):10.2f}{max(wall):10.2f}{statistics.median(cpu):10.1f}")


main()
