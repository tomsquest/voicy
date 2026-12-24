//! What the tray and the signals ask of voicy while it listens, or doesn't.

use std::collections::VecDeque;
use std::io::IsTerminal as _;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;

use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
use signal_hook::iterator::Signals;

#[derive(Clone, Copy)]
pub enum Request {
    Resume,
    Pause,
    /// Listens again, with the config read again, if listening.
    Reload,
    Quit,
}

/// A queue of them, shared by all its copies.
#[derive(Clone, Default)]
pub struct Requests(Arc<(Mutex<VecDeque<Request>>, Condvar)>);

impl Requests {
    pub fn send(&self, request: Request) {
        let (queue, sent) = &*self.0;
        lock(queue).push_back(request);
        sent.notify_one();
    }

    /// From now on, Ctrl+C and SIGTERM, systemd's stop, send Quit: the session ends
    /// cleanly, and the recordings it holds are written. SIGHUP sends Reload.
    pub fn take_signals(&self) -> Result<(), String> {
        let mut signals = vec![SIGINT, SIGTERM];
        // From a terminal, SIGHUP means the terminal closed: voicy quits with it.
        if !std::io::stdin().is_terminal() {
            signals.push(SIGHUP);
        }
        let mut signals = Signals::new(signals).map_err(|e| format!("signals: {e}"))?;
        let requests = self.clone();
        thread::spawn(move || {
            for signal in signals.forever() {
                if signal == SIGHUP {
                    eprintln!("SIGHUP: reading the config again");
                    requests.send(Request::Reload);
                } else {
                    requests.send(Request::Quit);
                }
            }
        });
        Ok(())
    }

    /// Whether one waits that ends the listening session: any but Resume.
    pub fn interrupting(&self) -> bool {
        lock(&self.0.0)
            .iter()
            .any(|request| !matches!(request, Request::Resume))
    }

    /// Takes those sent. Whether voicy listens after them, given whether it did
    /// before; None to quit.
    pub fn take(&self, listening: bool) -> Option<bool> {
        after(listening, lock(&self.0.0).drain(..))
    }

    /// [`Self::take`], once there is one.
    pub fn wait(&self, listening: bool) -> Option<bool> {
        let (queue, sent) = &*self.0;
        let mut queue = sent
            .wait_while(lock(queue), |queue| queue.is_empty())
            .unwrap_or_else(PoisonError::into_inner);
        after(listening, queue.drain(..))
    }
}

fn after(listening: bool, requests: impl IntoIterator<Item = Request>) -> Option<bool> {
    requests
        .into_iter()
        .try_fold(listening, |listening, request| match request {
            Request::Quit => None,
            Request::Pause => Some(false),
            Request::Resume => Some(true),
            Request::Reload => Some(listening),
        })
}

/// Poisoned or not: the queue stays usable.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::Request::{Pause, Quit, Reload, Resume};
    use super::*;

    #[test]
    fn requests_fold_into_listening_or_not() {
        assert_eq!(after(true, [Reload]), Some(true));
        assert_eq!(after(false, [Reload]), Some(false));
        assert_eq!(after(true, [Pause, Reload]), Some(false));
        assert_eq!(after(true, [Reload, Pause]), Some(false));
        assert_eq!(after(false, [Resume, Reload]), Some(true));
        assert_eq!(after(true, [Reload, Quit, Resume]), None);
    }

    #[test]
    fn each_request_is_taken_once_and_all_but_resume_interrupt() {
        let requests = Requests::default();
        requests.send(Resume);
        assert!(!requests.interrupting());
        requests.clone().send(Pause);
        assert!(requests.interrupting());
        assert_eq!(requests.wait(true), Some(false));
        assert!(!requests.interrupting());
        assert_eq!(requests.take(true), Some(true));
    }
}
