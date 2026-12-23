//! Work that takes longer than a frame, on a thread of its own. One at a
//! time: there is one repeater on the cable.

use std::io::{self, Write};
use std::sync::{Arc, Mutex, MutexGuard};

use crate::repeater::Repeater;

/// What the window shows and the work changes.
#[derive(Default)]
pub struct State {
    /// What is being done now.
    pub busy: Option<&'static str>,
    /// How the last work ended, when it failed.
    pub error: Option<String>,
    pub log: String,
    pub repeater: Option<Repeater>,
    /// The firmware files on this computer.
    pub kept: Vec<String>,
}

/// The state, shared with the thread that works.
#[derive(Clone, Default)]
pub struct Shared(Arc<Mutex<State>>);

/// Enough to read back; the log must not grow for weeks.
const MAX_LOG: usize = 64 * 1024;

impl Shared {
    pub fn lock(&self) -> MutexGuard<'_, State> {
        // Work that panicked leaves a usable state behind.
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Starts `work` unless other work is going on. `redraw` is called
    /// when there is something new to see.
    pub fn start(
        &self,
        busy: &'static str,
        redraw: impl Fn() + Send + 'static,
        work: impl FnOnce(&Shared, &mut Log) -> Result<(), String> + Send + 'static,
    ) {
        {
            let mut state = self.lock();
            if state.busy.is_some() {
                return;
            }
            state.busy = Some(busy);
            state.error = None;
        }
        let shared = self.clone();
        std::thread::spawn(move || {
            let mut log = Log(shared.clone(), Box::new(redraw));
            // A panic must not leave the window busy for ever.
            let work = std::panic::AssertUnwindSafe(|| work(&shared, &mut log));
            let result = std::panic::catch_unwind(work)
                .unwrap_or_else(|_| Err("Something went wrong in this program.".into()));
            let mut state = shared.lock();
            state.busy = None;
            state.error = result.err();
            drop(state);
            log.1();
        });
    }
}

/// Writes to the log in the window.
pub struct Log(Shared, Box<dyn Fn() + Send>);

impl Write for Log {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let mut state = self.0.lock();
        state.log += &String::from_utf8_lossy(bytes);
        if state.log.len() > MAX_LOG {
            let cut = state.log.ceil_char_boundary(state.log.len() - MAX_LOG / 2);
            state.log.drain(..cut);
        }
        drop(state);
        (self.1)();
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    fn wait(shared: &Shared) {
        let end = Instant::now() + Duration::from_secs(5);
        while shared.lock().busy.is_some() {
            assert!(Instant::now() < end);
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn one_thing_at_a_time() {
        let shared = Shared::default();
        let (go, wait_for_go) = mpsc::channel::<()>();
        shared.start(
            "first",
            || {},
            move |_, log| {
                wait_for_go.recv().unwrap();
                writeln!(log, "done").unwrap();
                Ok(())
            },
        );
        shared.start("second", || {}, |_, _| panic!("must not start"));
        assert_eq!(shared.lock().busy, Some("first"));
        go.send(()).unwrap();
        wait(&shared);
        assert_eq!(shared.lock().log, "done\n");
        assert_eq!(shared.lock().error, None);
    }

    #[test]
    fn a_panic_or_an_error_ends_the_work() {
        let shared = Shared::default();
        shared.start("breaks", || {}, |_, _| panic!("a bug"));
        wait(&shared);
        assert!(shared.lock().error.as_ref().unwrap().contains("went wrong"));
        shared.start("fails", || {}, |_, _| Err("no port".into()));
        wait(&shared);
        assert_eq!(shared.lock().error.as_deref(), Some("no port"));
    }

    #[test]
    fn the_log_stays_small() {
        let mut log = Log(Shared::default(), Box::new(|| {}));
        for _ in 0..20_000 {
            log.write_all("één regel\n".as_bytes()).unwrap();
        }
        assert!(log.0.lock().log.len() <= MAX_LOG);
    }
}
