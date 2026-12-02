use std::sync::Mutex;
use tokio::sync::{AcquireError, Semaphore, SemaphorePermit};

pub(crate) static READS: Semaphore = Semaphore::const_new(6);
// Payload units are MiB, including encoded request copies.
pub(crate) static PREPARATION_MEMORY: Semaphore = Semaphore::const_new(80);
pub(crate) static PAYLOAD: Semaphore = Semaphore::const_new(128);
pub(super) static IMAGE: Mutex<()> = Mutex::new(());

// Keep the shared read queue short enough for an interactive read to reach the
// front after at most four already-queued background admissions.
static BACKGROUND_QUEUE: Semaphore = Semaphore::const_new(4);

pub(crate) async fn background_read() -> Result<SemaphorePermit<'static>, AcquireError> {
    let queue_slot = BACKGROUND_QUEUE.acquire().await?;
    let read = READS.acquire().await?;
    drop(queue_slot);
    Ok(read)
}
