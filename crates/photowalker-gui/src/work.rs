//! Work that waits, on a disk, a server or a person, kept off the threads that
//! draw.

use std::panic::{AssertUnwindSafe, catch_unwind};

use anyhow::{Result, anyhow};
use futures::channel::oneshot;

/// Runs `work` on a thread of its own. None when it panicked.
pub fn off<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> impl Future<Output = Option<T>> {
    let (tell, told) = oneshot::channel();
    std::thread::spawn(move || {
        // Whoever asked may have gone.
        let _ = tell.send(work());
    });
    async move { told.await.ok() }
}

/// The same for work that keeps a processor busy, of which there is no use
/// starting more than there are processors.
pub fn crunch<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> impl Future<Output = Option<T>> {
    let (tell, told) = oneshot::channel();
    rayon::spawn(move || {
        if let Ok(done) = caught("", || Ok(work())) {
            let _ = tell.send(done);
        }
    });
    async move { told.await.ok() }
}

/// Makes an error of a panic, saying `failed`. On rayon's threads one would end
/// the app, and elsewhere leave the page waiting. Photos and tracks are files
/// from anywhere, and one that breaks a decoder is no reason to leave the rest.
pub fn caught<T>(failed: &'static str, work: impl FnOnce() -> Result<T>) -> Result<T> {
    catch_unwind(AssertUnwindSafe(work)).unwrap_or_else(|_| Err(anyhow!(failed)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn work_that_panics_is_one_failure_and_not_the_end() {
        let broken = || -> Option<u8> { [].first().copied().or_else(|| panic!("a bad photo")) };
        assert_eq!(futures::executor::block_on(crunch(broken)), None);
        assert_eq!(futures::executor::block_on(crunch(|| 1)), Some(1));
        let said = caught("it failed", || Ok(broken())).expect_err("a panic");
        assert_eq!(said.to_string(), "it failed");
    }
}
