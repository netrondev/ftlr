//! Work on many functions that several threads share.

use std::sync::atomic::{AtomicUsize, Ordering};

/// How many threads there may be: `FTL_THREADS`, or one for each core.
pub fn threads() -> usize {
    let given = std::env::var("FTL_THREADS").ok().and_then(|n| n.parse().ok());
    given.unwrap_or_else(|| std::thread::available_parallelism().map_or(1, |n| n.get().min(16))).max(1)
}

/// Gives `f(state, k)` for each `k` below `n`, in order, with a thread for each state.
pub fn in_order<S: Send, R: Send>(n: usize, states: &mut [S], f: impl Fn(&mut S, usize) -> R + Sync) -> Vec<R> {
    /// What a thread takes at a time: enough to rarely meet others, and few as some take long.
    const SOME: usize = 8;
    if states.len() == 1 || n <= SOME {
        return (0..n).map(|k| f(&mut states[0], k)).collect();
    }
    let next = AtomicUsize::new(0);
    let mut all: Vec<Option<R>> = (0..n).map(|_| None).collect();
    let work = |state: &mut S| {
        ftl_alloc::arrive();
        let mut made = vec![];
        loop {
            let from = next.fetch_add(SOME, Ordering::Relaxed);
            if from >= n {
                ftl_alloc::depart();
                return made;
            }
            made.extend((from..n.min(from + SOME)).map(|k| (k, f(state, k))));
        }
    };
    let work = &work;
    ftl_alloc::leave();
    std::thread::scope(|s| {
        let start = |state| std::thread::Builder::new().stack_size(1 << 27).spawn_scoped(s, move || work(state)).expect("a thread starts");
        let threads: Vec<_> = states.iter_mut().take(n.div_ceil(SOME)).map(start).collect();
        for t in threads {
            match t.join() {
                Ok(made) => made.into_iter().for_each(|(k, x)| all[k] = Some(x)),
                Err(what) => std::panic::resume_unwind(what),
            }
        }
    });
    all.into_iter().map(|x| x.expect("each has a result")).collect()
}
