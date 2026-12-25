//! Work that waits, on a disk, a server or a person, kept off the threads that
//! draw.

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
        let _ = tell.send(work());
    });
    async move { told.await.ok() }
}
