use std::env;
use syathir::prelude::*;
use syathir::schedule::{every_minute, job, Schedule, Task};

#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<String> = env::args().collect();
    let action = args.get(1).map(|s| s.as_str()).unwrap_or("run");

    let schedule = Schedule::new().task(
        Task::cron(
            "heartbeat",
            every_minute(),
            job(|| async {
                println!("Scheduled heartbeat executed.");
                Ok(())
            }),
        )
        .on_success(|| async {
            println!("Task [heartbeat] completed successfully.");
        })
        .on_failure(|err| async move {
            eprintln!("Task [heartbeat] failed: {err}");
        }),
    );

    match action {
        "list" => {
            println!("Registered Scheduled Tasks:");
            for (name, trigger) in schedule.describe() {
                println!("  - {name}: {trigger}");
            }
        }
        "run" => {
            let force = args.iter().any(|a| a == "--force");
            let executed = if force {
                schedule.run_all().await?
            } else {
                schedule.run_due().await?
            };
            if executed.is_empty() {
                println!("No tasks were due.");
            } else {
                for task in executed {
                    println!("Executed: {task}");
                }
            }
        }
        "daemon" | "work" => {
            println!("Starting schedule daemon...");
            schedule.spin_intervals().await?;
        }
        other => {
            eprintln!("Unknown action '{other}'. Use 'list', 'run', or 'daemon'.");
        }
    }
    Ok(())
}
