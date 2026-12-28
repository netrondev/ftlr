//! How large futures are, and that what shares a place in them stays as it is.
use std::{
    future::Future,
    pin::Pin,
    task::{Context, Poll, Waker},
};
fn block<F: Future>(f: F) -> F::Output {
    let mut f = Box::pin(f);
    loop {
        if let Poll::Ready(x) = f.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
            return x;
        }
    }
}
struct Later(u8);
impl Future for Later {
    type Output = ();
    fn poll(mut self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<()> {
        if self.0 == 0 {
            Poll::Ready(())
        } else {
            self.0 -= 1;
            Poll::Pending
        }
    }
}
struct D(&'static str, [u8; 100]);
impl Drop for D {
    fn drop(&mut self) {
        println!(
            "drop {} {}",
            self.0,
            self.1.iter().map(|&x| x as u32).sum::<u32>()
        );
    }
}
fn d(s: &'static str, x: u8) -> D {
    D(s, [x; 100])
}
async fn leaf(x: u8) -> u32 {
    let a = [x; 200];
    Later(2).await;
    a.iter().map(|&x| x as u32).sum()
}
async fn many(x: u8) -> u32 {
    let a = leaf(x).await;
    let b = leaf(x + 1).await;
    let c = leaf(x + 2).await;
    let e = leaf(x + 3).await;
    a + b * 2 + c * 3 + e * 4
}
async fn deep(x: u8) -> u32 {
    many(x).await + many(x + 1).await + many(x + 2).await + {
        let y = many(x + 3).await;
        y * 2
    }
}
async fn deeper(x: u8) -> u32 {
    let mut n = 0;
    for k in 0..3 {
        n += deep(x + k).await;
        n ^= deep(x).await;
    }
    match deep(1).await {
        0 => 1,
        k => k + n + deep(2).await,
    }
}
async fn leaves(n: u8) -> Result<u32, String> {
    let mut sum = 0;
    let keep = d("keep", 1);
    for k in 0..n {
        let own = d("own", k);
        if k == 2 {
            leaf(k).await;
            continue;
        }
        let r = other(k).await?;
        if k == 4 {
            let l = d("last", 9);
            sum += r + leaf(k).await;
            Later(1).await;
            drop(l);
            break;
        }
        let more = d("more", k + 1);
        Later(1).await;
        sum += r + own.1[3] as u32 + more.1[99] as u32;
    }
    Later(1).await;
    Ok(sum + keep.1[7] as u32)
}
async fn other(k: u8) -> Result<u32, String> {
    let big = d("big", k);
    Later(1).await;
    if k == 7 {
        return Err(format!("seven {}", big.1[5]));
    }
    let t = (d("x", 1), d("y", 2));
    let (x, _) = t;
    Later(1).await;
    Ok(x.1[4] as u32 + leaf(k).await)
}
async fn refs(v: &mut Vec<u32>) -> usize {
    let a = [3u64; 30];
    let r = &a;
    let f = async {
        Later(1).await;
        v.push(r[4] as u32);
        v.len()
    };
    let b = [4u64; 40];
    let g = async {
        Later(2).await;
        b[3] as usize + r[1] as usize
    };
    let n = f.await;
    let m = g.await;
    let c = async move {
        Later(1).await;
        a.iter().sum::<u64>() as usize + n + m
    };
    c.await
}
async fn choose(x: u8) -> u32 {
    let s = match x {
        0 => {
            let k = [1u32; 50];
            Later(1).await;
            k[2]
        }
        1 => {
            let k = d("one", 2);
            Later(1).await;
            k.1[1] as u32
        }
        _ => {
            let v = vec![x; 9];
            let n = leaf(x).await;
            n + v.len() as u32
        }
    };
    let k = [s; 60];
    Later(1).await;
    if let Some(q) = Some(d("some", x)).as_ref() {
        Later(1).await;
        return q.1[0] as u32 + k[59];
    }
    0
}
fn stop(n: usize) {
    let mut f = Box::pin(leaves(5));
    let mut c = Context::from_waker(Waker::noop());
    for _ in 0..n {
        if f.as_mut().poll(&mut c).is_ready() {
            println!("ready");
            return;
        }
    }
    println!("stop after {n}");
}
async fn panics(n: u8) -> u32 {
    let _z = 0;
    let a = d("before", 3);
    let x = leaf(n).await;
    let b = d("while", 4);
    Later(1).await;
    if n == 1 {
        panic!("now");
    }
    let c = d("after", 5);
    Later(1).await;
    x + (a.1[0] + b.1[0] + c.1[0]) as u32
}
fn main() {
    println!(
        "{} {} {} {}",
        block(many(1)),
        block(deep(1)),
        block(deeper(1)),
        size_of_val(&deeper(1)) < 2000
    );
    println!("{:?}", block(leaves(5)));
    println!("{:?}", block(leaves(8)));
    println!("{:?}", block(leaves(2)));
    let mut v = vec![];
    println!("{} {v:?}", block(refs(&mut v)));
    for k in 0..3 {
        println!("{}", block(choose(k)));
    }
    for n in 0..12 {
        stop(n);
    }
    std::panic::set_hook(Box::new(|_| {}));
    for n in 0..2 {
        println!(
            "{:?}",
            std::panic::catch_unwind(|| block(panics(n))).map_err(|_| "panic")
        );
    }
    async fn seven() -> Result<u32, String> {
        let v = other(6).await?;
        let w = other(7).await?;
        Ok(v + w)
    }
    println!("{:?}", block(seven()));
}
