//! When temporaries, operands and parts of a value are destroyed: at the end of a function, when it is
//! left early, and when any of its steps panics. `tools/drops.py` makes many more of these.
use of_2018::orders::{D, d, pair, run, some};

struct S {
    a: D,
    b: (D, D),
    c: Option<D>,
}
fn base(on: bool) -> Option<S> {
    let c = some(on, d(90))?;
    Some(S {
        a: d(91),
        b: (d(92), d(93)),
        c: Some(c),
    })
}

/// Only what the reference is into lives on.
fn extended() -> D {
    let x = &(S {
        c: some((&d(1)).yes(), d(2)),
        b: (d(3), d(4)),
        a: d(5),
    })
    .b
    .1;
    x.yes();
    let y = &[d(6), d(7)][d(8).number() as usize % 2];
    y.yes();
    let z = Some(&pair(d(9), d(10)));
    z.unwrap().yes();
    let w = match d(11).yes() {
        true => &d(12),
        false => &d(13),
    };
    w.yes();
    d(14)
}
/// Operands go before the temporaries that later ones need, except in the outermost expression.
fn operands() -> Option<D> {
    let r = d(1);
    let x = Some(pair(r, some((&d(2)).yes(), d(3))?));
    let y = pair(d(4), some((&d(5)).yes(), d(6)).unwrap_or_else(|| d(7)));
    drop(x);
    Some(pair(y, some(d(8).yes(), d(9))?))
}
fn outermost() -> D {
    pair(
        d(1),
        some(d(2).yes(), pair(d(3), d(4))).unwrap_or_else(|| d(5)),
    )
}
fn rest_of_a_struct(on: bool) -> Option<D> {
    let s = S {
        a: d(1),
        c: None,
        ..base(on)?
    };
    Some(s.b.1)
}
fn conditions() -> D {
    if d(1).yes() || d(2).yes() && !d(3).yes() {
        d(4);
    }
    if let Some(x) = some(d(5).yes(), d(6)) {
        x.yes();
    } else {
        d(7);
    }
    let n = if let Some(x) = some(d(8).yes(), d(9)) {
        x.number()
    } else {
        1
    } + d(10).number();
    while d(11).yes() && n > 100 {}
    match some(d(12).yes(), d(13)) {
        Some(x) if x.yes() && d(14).yes() => x,
        Some(x) => pair(x, d(15)),
        None => d(16),
    }
}

fn main() {
    std::panic::set_hook(Box::new(|_| {}));
    run("extended", || drop(extended()));
    run("operands", || drop(operands()));
    run("outermost", || drop(outermost()));
    run("rest of a struct", || drop(rest_of_a_struct(true)));
    run("no rest of a struct", || drop(rest_of_a_struct(false)));
    run("conditions", || drop(conditions()));
    run("conditions before 2024", || {
        drop(of_2018::orders::conditions())
    });
    run("end of a block before 2024", || {
        drop(of_2018::orders::ends())
    });
}
