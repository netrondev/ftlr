# Tools for work on ftlr

| | |
|---|---|
| `bench.py` | times builds of a package from nothing and after changes, with rustc and with ftlr in turns |
| `ui.py` | runs rustc's own run-pass tests with ftlr, and compares with an earlier run |
| `drops.py` | makes random programs, and compares with rustc in which order values are destroyed, also when something panics |
| `lengths.py` | makes random functions that add and compare, and checks what the optimizer decides |
| `record.sh` | records how cargo calls rustc in a build |
| `names.sh`, `compare-names.py`, `compare-types.py` | compare what ftlr finds out about each name and type in a recorded build with what rustc says |

`drops.py` and `lengths.py` need to know the standard library that `cargo ftlr setup` made, and the compiler if it is not in `PATH`:

    export FTLR_LIBRARY=~/.cache/ftlr/0.1.0/library FTLR=target/release/ftlr
    tools/drops.py --programs 100 --worse
    tools/lengths.py --programs 100

`names.sh` needs the program `rustc-names`, which uses the internals of rustc (a nightly with `rustc-dev`). To
repeat the comparison for a build, with a new `CARGO_TARGET_DIR` each time:

    RUSTC_BOOTSTRAP=1 RUSTFLAGS=-Zforce-unstable-if-unmarked \
        tools/record.sh library-records cargo build --release --manifest-path RUST/library/sysroot/Cargo.toml \
        --features panic-unwind,backtrace
    tools/record.sh records cargo build --release        # in the project's directory
    tools/names.sh library-records records work            # names
    TYPES=1 tools/names.sh library-records records work    # types
