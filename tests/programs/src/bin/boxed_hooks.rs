//! Closures that give closures, in boxes.

type Hook = Box<dyn Send + Fn(&u32) -> Box<dyn Send + FnOnce()>>;
struct S {
    hook: Hook,
    n: Option<u8>,
}
fn add<F, G>(hook: F) -> Box<S>
where
    F: 'static + Send + Fn(&u32) -> G,
    G: 'static + Send + FnOnce(),
{
    Box::new(S {
        hook: Box::new(move |t| Box::new(hook(t))),
        n: None,
    })
}
fn main() {
    let s = add(|x| {
        let y = *x;
        move || println!("hook {y}")
    });
    (s.hook)(&7)();
    println!("{:?}", s.n);
}
