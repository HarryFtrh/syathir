use std::sync::Arc;
use syathir::prelude::*;
use syathir::queue::{MemoryQueue, Worker};

#[tokio::main]
async fn main() -> Result<()> {
    let _ = AppConfig::from_env()?;

    println!("Starting Syathir Queue Worker daemon...");
    let queue = Arc::new(MemoryQueue::new());
    let worker = Worker::new(queue).with_sleep_interval(std::time::Duration::from_millis(250));

    worker.run_until_shutdown().await
}
