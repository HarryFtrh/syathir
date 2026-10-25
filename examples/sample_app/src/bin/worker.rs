use std::env;
use std::sync::Arc;
use syathir::prelude::*;
use syathir::queue::{MemoryQueue, Worker};

#[tokio::main]
async fn main() -> Result<()> {
    let _ = AppConfig::from_env()?;

    let args: Vec<String> = env::args().collect();
    let concurrency = args
        .windows(2)
        .find(|w| w[0] == "--concurrency" || w[0] == "-c")
        .and_then(|w| w[1].parse::<usize>().ok())
        .unwrap_or(1);

    println!("Starting Syathir Queue Worker daemon (concurrency: {concurrency})...");
    let queue = Arc::new(MemoryQueue::new());
    let worker = Worker::new(queue).with_sleep_interval(std::time::Duration::from_millis(250));

    worker.run_pool(concurrency).await
}
