use std::env;
use std::sync::Arc;
use syathir::prelude::*;
use syathir::queue::{MemoryQueue, Queue, Worker};

#[tokio::main]
async fn main() -> Result<()> {
    let config = AppConfig::from_env()?;

    let args: Vec<String> = env::args().collect();
    let concurrency = args
        .windows(2)
        .find(|w| w[0] == "--concurrency" || w[0] == "-c")
        .and_then(|w| w[1].parse::<usize>().ok())
        .unwrap_or(1);

    println!("Starting Syathir Queue Worker daemon (concurrency: {concurrency})...");
    println!("Worker configured queue driver: '{}'", config.queue.driver);
    let queue: Arc<dyn Queue> = match config.queue.driver.to_lowercase().as_str() {
        "redis" => {
            let redis_url = std::env::var("REDIS_URL").unwrap_or_else(|_| "redis://127.0.0.1:6379".to_string());
            println!(
                "Connecting worker to Redis queue: {} (channel: {})",
                redis_url, config.queue.default_queue
            );
            Arc::new(
                syathir::queue::RedisQueue::connect(&redis_url)?
                    .with_queue(&config.queue.default_queue),
            )
        }
        "database" => {
            let db_url = config.database.url.as_deref().unwrap_or("sqlite::memory:");
            println!("Connecting worker to Database queue on '{db_url}'");
            let db = syathir::orm::Db::connect(db_url).await?;
            Arc::new(
                syathir::queue::DatabaseQueue::new(db.conn.clone())
                    .with_queue(&config.queue.default_queue),
            )
        }
        _ => {
            println!("Notice: Using in-memory queue. Note that MemoryQueue does not receive jobs across separate OS processes.");
            Arc::new(MemoryQueue::new())
        }
    };
    let worker = Worker::new(queue).with_sleep_interval(std::time::Duration::from_millis(250));

    worker.run_pool(concurrency).await
}
