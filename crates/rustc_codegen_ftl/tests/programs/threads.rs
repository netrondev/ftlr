use std::cell::RefCell;
use std::sync::{atomic::*, mpsc, Arc, Barrier, Condvar, Mutex, OnceLock, RwLock};
use std::thread;
thread_local! { static LOCAL: RefCell<Vec<u32>> = const { RefCell::new(Vec::new()) }; static LAZY: u64 = 40 + 2; }
static ONCE: OnceLock<String> = OnceLock::new();
fn main() {
    let (m, a, small) = (Arc::new(Mutex::new(0u64)), Arc::new(AtomicU64::new(0)), Arc::new(AtomicU8::new(0)));
    let hs: Vec<_> = (0..8).map(|i| { let (m, a, small) = (m.clone(), a.clone(), small.clone()); thread::spawn(move || {
        for k in 0..2000 { *m.lock().unwrap() += k; a.fetch_add(k, Ordering::Relaxed); small.fetch_xor(k as u8, Ordering::SeqCst);
            LOCAL.with_borrow_mut(|l| l.push(i)); }
        ONCE.get_or_init(|| "once".into()); LOCAL.with_borrow(|l| l.len() as u64 + l[0] as u64) + LAZY.with(|x| *x) }) }).collect();
    println!("{:?}", hs.into_iter().map(|h| h.join().unwrap()).collect::<Vec<_>>());
    println!("{} {} {} {:?} {}", m.lock().unwrap(), a.load(Ordering::SeqCst), small.load(Ordering::Acquire), ONCE.get(), LOCAL.with_borrow(|l| l.len()));
    let (tx, rx) = mpsc::channel(); for i in 0..4 { let tx = tx.clone(); thread::spawn(move || for j in 0..100 { tx.send(i * j).unwrap(); }); } drop(tx);
    println!("{}", rx.iter().sum::<i32>());
    let v = vec![1, 2, 3, 4]; let rw = RwLock::new(0); let bar = Barrier::new(2);
    thread::scope(|s| { for c in v.chunks(2) { let (rw, bar) = (&rw, &bar); s.spawn(move || { bar.wait(); *rw.write().unwrap() += c.iter().sum::<i32>(); }); } });
    println!("{:?}", rw.read().unwrap());
    let pair = Arc::new((Mutex::new(false), Condvar::new())); let p2 = pair.clone();
    let t = thread::spawn(move || { *p2.0.lock().unwrap() = true; p2.1.notify_one(); });
    let mut g = pair.0.lock().unwrap(); while !*g { g = pair.1.wait(g).unwrap(); } drop(g); t.join().unwrap();
    let x = AtomicI16::new(-5); println!("{} {} {:?} {:?} {}", x.fetch_max(3, Ordering::SeqCst), x.fetch_min(-9, Ordering::SeqCst), x.compare_exchange(-9, 1, Ordering::SeqCst, Ordering::Relaxed), x.compare_exchange(5, 2, Ordering::SeqCst, Ordering::Relaxed), x.fetch_nand(3, Ordering::SeqCst));
    let b = AtomicBool::new(true); println!("{} {} {:?}", b.fetch_and(false, Ordering::SeqCst), b.swap(true, Ordering::AcqRel), b);
}
