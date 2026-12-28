//! How numbers with dots come out of macros.

macro_rules! k { ($($t:tt)*) => { concat!($(stringify!($t), "|"),*) } }
macro_rules! m {
    ($x:ident) => {
        ($x * 256.) as i32
    };
}
macro_rules! e {
    ($e:expr) => {
        stringify!($e)
    };
}
fn main() {
    let x = 1.5f64;
    println!(
        "{} {} {} {} {}",
        t(),
        m!(x),
        k!(x * 256. , 1. .. 2., 3.max(1) 1.0 2.e),
        e!(x * 256.),
        (x * 256.) as i32
    );
}
#[allow(dead_code)]
fn t() -> f64 {
    let x = ((1., 2.), 3.);
    let y = x.0.1;
    y + x.0.0 + 1.5e-3 + 2.0f32 as f64 + 0x1F as f64
}
