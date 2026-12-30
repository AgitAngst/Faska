//! Один поток для обеих проверок. Под замком только выбор задания, замена
//! ожидающей пары и отмена; чтение и освобождение копий выполняются без него.
use super::{Inputs, Results, analyze, folder};
use crate::compare::Side;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;

#[derive(Default)]
struct Pending {
    pair: Option<(u64, Inputs)>,
    folder: Option<folder::Job>,
    active: Option<folder::Ticket>,
}

#[derive(Default)]
struct Shared {
    pending: Mutex<Pending>,
    sequence: AtomicU64,
    cancel_folder: AtomicBool,
    stopped: AtomicBool,
}

enum Work {
    Pair(u64, Inputs),
    Folder(folder::Job),
}

impl Shared {
    fn queue(&self) -> MutexGuard<'_, Pending> {
        self.pending.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn stopped(&self) -> bool {
        self.stopped.load(Ordering::Acquire)
    }

    fn next(&self) -> Option<Work> {
        let mut queue = self.queue();
        if self.stopped() {
            return None;
        }
        if let Some((id, inputs)) = queue.pair.take() {
            return Some(Work::Pair(id, inputs));
        }
        let job = queue.folder.take()?;
        queue.active = Some(job.ticket);
        self.cancel_folder.store(false, Ordering::Release);
        Some(Work::Folder(job))
    }
}

pub struct Service {
    shared: Arc<Shared>,
    wake: mpsc::SyncSender<()>,
    done: Receiver<(u64, Results)>,
    pub(super) folder_done: Receiver<folder::Reply>,
    thread: Option<JoinHandle<()>>,
}

/// При аварийном выходе разбудить окно после отключения обоих каналов.
struct Exit<'a>(&'a Shared, &'a dyn Fn());

impl Drop for Exit<'_> {
    fn drop(&mut self) {
        if !self.0.stopped.swap(true, Ordering::AcqRel) {
            (self.1)();
        }
    }
}

impl Service {
    pub fn start() -> std::io::Result<Self> {
        Self::notifying(|| {})
    }

    pub fn notifying(notify: impl Fn() + Send + 'static) -> std::io::Result<Self> {
        Self::spawn(notify, folder::Job::execute)
    }

    pub(super) fn spawn(
        notify: impl Fn() + Send + 'static,
        check: impl Fn(&folder::Job, &dyn Fn() -> bool) -> folder::Reply + Send + 'static,
    ) -> std::io::Result<Self> {
        let (wake, events) = mpsc::sync_channel(1);
        let (ready, done) = mpsc::channel();
        let (folder_ready, folder_done) = mpsc::channel();
        let shared = Arc::<Shared>::default();
        let state = shared.clone();
        let thread = std::thread::Builder::new().name("faska-audit".into()).spawn(move || {
            let _exit = Exit(&state, &notify);
            let (ready, folder_ready) = (ready, folder_ready);
            while events.recv().is_ok() && !state.stopped() {
                while let Some(job) = state.next() {
                    match job {
                        Work::Pair(id, inputs) => {
                            let cancelled = || state.stopped() || state.sequence.load(Ordering::Acquire) != id;
                            if let Some(results) = pair(inputs, &cancelled) {
                                let _ = ready.send((id, results));
                            }
                        }
                        Work::Folder(job) => {
                            let cancelled = || state.stopped() || state.cancel_folder.load(Ordering::Acquire);
                            let reply = check(&job, &cancelled);
                            state.queue().active = None;
                            // Даже отменённому заданию нужен ответ: копия уже освобождена.
                            let _ = folder_ready.send(reply);
                        }
                    }
                    notify();
                }
            }
        })?;
        Ok(Self { shared, wake, done, folder_done, thread: Some(thread) })
    }

    pub fn stopped(&self) -> bool {
        self.shared.stopped()
    }

    fn signal(&self) -> bool {
        !matches!(self.wake.try_send(()), Err(mpsc::TrySendError::Disconnected(_)))
    }

    pub fn submit(&self, inputs: Inputs) -> bool {
        if self.stopped() {
            return false;
        }
        let id = self.shared.sequence.fetch_add(1, Ordering::AcqRel) + 1;
        let replaced = self.shared.queue().pair.replace((id, inputs));
        drop(replaced);
        self.signal()
    }

    pub fn cancel(&self) {
        self.shared.sequence.fetch_add(1, Ordering::AcqRel);
        let abandoned = self.shared.queue().pair.take();
        drop(abandoned);
    }

    pub fn receive(&self) -> Option<Results> {
        self.done.try_iter().find(|(id, _)| *id == self.shared.sequence.load(Ordering::Acquire)).map(|(_, pair)| pair)
    }

    pub(super) fn submit_folder(&self, job: folder::Job) -> bool {
        let mut queue = self.shared.queue();
        if self.stopped() || queue.active.is_some() || queue.folder.is_some() {
            return false;
        }
        queue.folder = Some(job);
        self.signal()
    }

    /// `true` — ещё не начато, ждать подтверждения от потока не нужно.
    pub(super) fn remove_folder(&self, ticket: folder::Ticket) -> bool {
        let mut queue = self.shared.queue();
        if queue.folder.as_ref().is_some_and(|job| job.ticket == ticket) {
            queue.folder = None;
            return true;
        }
        if queue.active == Some(ticket) {
            self.shared.cancel_folder.store(true, Ordering::Release);
        }
        false
    }

    pub fn request_stop(&self) {
        self.shared.stopped.store(true, Ordering::Release);
        let abandoned = std::mem::take(&mut *self.shared.queue());
        drop(abandoned);
        self.signal();
    }

    #[cfg(test)]
    pub(super) fn wait_result(&self, timeout: std::time::Duration) -> Results {
        loop {
            let (id, results) = self.done.recv_timeout(timeout).unwrap();
            if id == self.shared.sequence.load(Ordering::Acquire) {
                return results;
            }
        }
    }
}

fn pair(inputs: Inputs, cancelled: &dyn Fn() -> bool) -> Option<Results> {
    let mut results = Results::default();
    for side in Side::BOTH {
        if let Some(input) = &inputs[side] {
            results[side] = Some(Arc::new(analyze(input, cancelled)?));
        }
    }
    (!cancelled()).then_some(results)
}

impl Drop for Service {
    fn drop(&mut self) {
        self.request_stop();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
