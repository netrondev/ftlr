//! A second thread that finishes functions while the first one makes more of them: the
//! optimizations that need nothing else, and packing, which are about a quarter of the work.
//!
//! What a function refers to is only known after that, and decides what is made next. So that the
//! order, and with it the output, does not depend on threads, the list of what to make has
//! a place for it, and the first thread waits only when it gets there.

use std::collections::VecDeque;
use std::sync::mpsc::{Receiver, SyncSender, channel, sync_channel};
use std::thread::JoinHandle;

use ftl_ir::{Function, Packed, Sym};

/// How many functions go to the other thread at once.
const BATCH: usize = 64;
/// How many batches may wait for it, as unfinished functions take much memory.
const WAITING: usize = 32;

struct Work {
    s: Sym,
    /// Goes back unchanged to the thread that made it, for the memory to be used again.
    f: Box<Function>,
    packed: Option<Box<Packed>>,
    refs: Vec<Sym>,
}

pub struct Helper {
    now: Vec<Work>,
    to: SyncSender<Vec<Work>>,
    from: Receiver<Vec<Work>>,
    refs: VecDeque<Vec<Sym>>,
    thread: JoinHandle<()>,
}

impl Helper {
    /// `finish` gives what a function refers to.
    pub fn start(finish: impl Fn(&mut Function) -> Vec<Sym> + Send + 'static) -> Option<Helper> {
        let (to, jobs) = sync_channel::<Vec<Work>>(WAITING);
        let (done, from) = channel();
        let run = move || {
            for mut batch in jobs {
                for w in &mut batch {
                    // A copy, so that each thread gets back the memory that it took.
                    let mut f = Function::clone(&w.f);
                    w.refs = finish(&mut f);
                    w.packed = Some(Box::new(ftl_opt::pack(&f)));
                }
                if done.send(batch).is_err() {
                    return;
                }
            }
        };
        let thread = std::thread::Builder::new().stack_size(1 << 26).spawn(run).ok()?;
        Some(Helper { now: vec![], to, from, refs: VecDeque::new(), thread })
    }
    /// Waits for the end of the thread, for the process to have only one when it is copied.
    pub fn end(self) {
        drop(self.to);
        let _ = self.thread.join();
    }
    pub fn add(&mut self, s: Sym, f: Box<Function>, done: impl FnMut(Sym, Box<Packed>)) {
        self.now.push(Work { s, f, packed: None, refs: vec![] });
        if self.now.len() == BATCH {
            self.send();
            self.receive(false, done);
        }
    }
    fn send(&mut self) {
        let batch = std::mem::replace(&mut self.now, Vec::with_capacity(BATCH));
        self.to.send(batch).expect("the other thread runs until this is dropped");
    }
    /// Takes what is finished. `wait` asks for at least one batch.
    fn receive(&mut self, wait: bool, mut done: impl FnMut(Sym, Box<Packed>)) {
        let first = wait.then(|| self.from.recv().expect("something was sent"));
        for batch in first.into_iter().chain(self.from.try_iter()) {
            for w in batch {
                done(w.s, w.packed.expect("the other thread packs it"));
                self.refs.push_back(w.refs);
            }
        }
    }
    /// What the next function refers to, in the order in which they were added.
    pub fn next(&mut self, done: impl FnMut(Sym, Box<Packed>)) -> Vec<Sym> {
        if self.refs.is_empty() {
            if !self.now.is_empty() {
                self.send();
            }
            self.receive(true, done);
        }
        self.refs.pop_front().expect("one is there for each that was added")
    }
}
