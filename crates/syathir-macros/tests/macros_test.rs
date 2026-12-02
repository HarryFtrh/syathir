#![forbid(unsafe_code)]

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use syathir_core::Result;
use syathir_macros::{job, ApiResource};
use syathir_queue::{Job, MemoryQueue, Queue, Worker};
use syathir_http::resource::Resource;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SendReceiptEmail {
    order_id: String,
}

static RECEIPTS_SENT: AtomicUsize = AtomicUsize::new(0);

#[job(
    crate_path = "syathir_queue",
    queue = "emails",
    retries = 4,
    backoff_ms = 250,
    timeout = 30,
    delay_ms = 5,
    serde = true
)]
impl SendReceiptEmail {
    pub fn new(order_id: impl Into<String>) -> Self {
        Self {
            order_id: order_id.into(),
        }
    }

    async fn handle(&self) -> Result<()> {
        assert!(!self.order_id.is_empty());
        RECEIPTS_SENT.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

#[derive(Debug, Clone, ApiResource)]
#[resource(crate_path = "syathir_http::resource")]
struct UserModel {
    pub id: u64,
    #[resource(rename = "fullName")]
    pub full_name: String,
    #[resource(skip)]
    pub password_hash: String,
    #[resource(skip_if_none)]
    pub avatar_url: Option<String>,
}

#[tokio::test]
async fn test_job_macro_metadata_serialization_and_execution() {
    let j = SendReceiptEmail::new("ord_99");
    assert_eq!(j.job_name(), "send_receipt_email");
    assert_eq!(j.queue_name(), "emails");
    assert_eq!(j.max_retries(), 4);
    assert_eq!(j.base_backoff_ms(), 250);
    assert_eq!(j.timeout_secs(), Some(30));
    assert_eq!(j.delay_ms(), 5);

    let payload = j.serialize_payload().unwrap();
    assert!(payload.contains("ord_99"));

    let q = Arc::new(MemoryQueue::new());
    q.push(Box::new(j)).await.unwrap();
    let worker = Worker::new(q).without_restart_signal();
    tokio::time::sleep(std::time::Duration::from_millis(15)).await;
    assert!(worker.process_next().await.unwrap());
    assert_eq!(RECEIPTS_SENT.load(Ordering::SeqCst), 1);
}

#[test]
fn test_derive_api_resource_skip_rename_and_skip_if_none() {
    let u1 = UserModel {
        id: 7,
        full_name: "Budi Santoso".to_string(),
        password_hash: "argon2id$secret".to_string(),
        avatar_url: None,
    };

    let json_val = UserModel::one(&u1);
    assert_eq!(json_val["id"], 7);
    assert_eq!(json_val["fullName"], "Budi Santoso");
    assert!(json_val.get("password_hash").is_none());
    assert!(json_val.get("avatar_url").is_none());

    let u2 = UserModel {
        avatar_url: Some("https://cdn.example.com/a.png".to_string()),
        ..u1
    };
    let obj_val = u2.to_resource_object().into_value();
    assert_eq!(obj_val["avatar_url"], "https://cdn.example.com/a.png");
}

#[test]
fn test_syathir_main_attribute_executes_async_body() {
    #[syathir_macros::main(flavor = "current_thread")]
    async fn sample_entry() -> Result<usize> {
        tokio::task::yield_now().await;
        Ok(42)
    }

    assert_eq!(sample_entry().unwrap(), 42);
}
