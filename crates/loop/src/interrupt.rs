//! Ctrl-C and a kill, caught so the loop can stop its session and close
//! the attempt in the record before it exits.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// Raised once SIGINT, SIGTERM or SIGHUP arrives. Only one per process.
#[derive(Debug, Clone)]
pub struct Interrupt(Arc<AtomicBool>);

impl Interrupt {
    /// Catches the signals from now on, in place of exiting.
    ///
    /// # Errors
    ///
    /// The handler could not be set, or one was set already.
    pub fn install() -> Result<Self, ctrlc::Error> {
        let flag = Arc::new(AtomicBool::new(false));
        let raised = Arc::clone(&flag);
        ctrlc::set_handler(move || raised.store(true, Ordering::SeqCst))?;
        Ok(Self(flag))
    }

    #[must_use]
    pub fn raised(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}
