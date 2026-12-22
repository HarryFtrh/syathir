use std::env;
use std::sync::Arc;
use std::time::Duration;
use syathir::prelude::*;
use syathir::queue::{MemoryQueue, Queue, Worker};

fn parse_arg<T: std::str::FromStr>(args: &[String], long: &str, short: Option<&str>) -> Option<T> {
    args.windows(2)
        .find(|w| w[0] == long || short.is_some_and(|s| w[0] == s))
        .and_then(|w| w[1].parse::<T>().ok())
}

#[tokio::main]
async fn main() -> Result<()> {
    let config = AppConfig::from_env()?;
    let args: Vec<String> = env::args().collect();

    let queue_name = parse_arg::<String>(&args, "--queue", Some("-q"))
        .unwrap_or_else(|| config.queue.default_queue.clone());
    let concurrency = parse_arg::<usize>(&args, "--concurrency", Some("-c")).unwrap_or(1);
    let sleep_ms = parse_arg::<u64>(&args, "--sleep", None).unwrap_or(250);

    println!(
        "Starting Syathir Queue Worker daemon (queue: '{queue_name}', concurrency: {concurrency})..."
    );
    println!("Worker configured queue driver: '{}'", config.queue.driver);
    let queue: Arc<dyn Queue> = match config.queue.driver.to_lowercase().as_str() {
        "redis" => {
            let redis_url =
                std::env::var("REDIS_URL").unwrap_or_else(|_| "redis://127.0.0.1:6379".to_string());
            println!(
                "Connecting worker to Redis queue: {} (channel: {queue_name})",
                syathir::orm::redact_database_url(&redis_url)
            );
            Arc::new(syathir::queue::RedisQueue::connect(&redis_url)?.with_queue(&queue_name))
        }
        "database" => {
            let db_url = config.database.url.as_deref().unwrap_or("sqlite::memory:");
            println!(
                "Connecting worker to Database queue on '{}' (queue: '{queue_name}')",
                syathir::orm::redact_database_url(db_url)
            );
            let db = syathir::orm::Db::connect(db_url).await?;
            let q = syathir::queue::DatabaseQueue::new(db.conn.clone()).with_queue(&queue_name);
            q.ensure_table().await?;
            Arc::new(q)
        }
        _ => {
            println!("Notice: Using in-memory queue. Note that MemoryQueue does not receive jobs across separate OS processes.");
            Arc::new(MemoryQueue::new())
        }
    };

    let mut worker = Worker::new(queue).with_sleep_interval(Duration::from_millis(sleep_ms));
    if let Some(max_jobs) = parse_arg::<usize>(&args, "--max-jobs", None) {
        worker = worker.with_max_jobs(max_jobs);
    }
    if let Some(max_time) = parse_arg::<u64>(&args, "--max-time", None) {
        worker = worker.with_max_time(Duration::from_secs(max_time));
    }
    if let Some(memory_mb) = parse_arg::<usize>(&args, "--memory", None) {
        worker = worker.with_max_memory_mb(memory_mb);
    }
    if let Some(timeout_secs) = parse_arg::<u64>(&args, "--timeout", None) {
        worker = worker.with_job_timeout(Duration::from_secs(timeout_secs));
    }
    if let Some(drain_secs) = parse_arg::<u64>(&args, "--drain-timeout", None) {
        worker = worker.with_drain_timeout(Duration::from_secs(drain_secs));
    }

    worker.run_pool(concurrency).await
}
