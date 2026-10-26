use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use syathir_core::Result;
use syathir_event::{Event, EventBus, Listener, ShouldQueue};
use syathir_queue::Job;

#[derive(Clone, Debug, Serialize, Deserialize)]
struct UserRegistered {
    user_id: u64,
    email: String,
}

impl Event for UserRegistered {
    fn event_name() -> &'static str {
        "user.registered"
    }
}

struct WelcomeEmailListener {
    counter: Arc<AtomicUsize>,
}

#[async_trait]
impl Listener<UserRegistered> for WelcomeEmailListener {
    async fn handle(&self, event: &UserRegistered) -> Result<()> {
        assert_eq!(event.user_id, 42);
        self.counter.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct OrderPlaced {
    order_id: String,
}

impl Event for OrderPlaced {
    fn event_name() -> &'static str {
        "order.placed"
    }
}

impl ShouldQueue for OrderPlaced {}

#[tokio::test]
async fn test_event_bus_dispatch_and_multiple_listeners() {
    let bus = EventBus::new();
    let email_counter = Arc::new(AtomicUsize::new(0));
    let audit_counter = Arc::new(AtomicUsize::new(0));

    // Register typed listener
    bus.listen(WelcomeEmailListener {
        counter: email_counter.clone(),
    });

    // Register inline closure listener
    let audit_clone = audit_counter.clone();
    bus.listen_fn::<UserRegistered, _, _>(move |event| {
        let cnt = audit_clone.clone();
        let email = event.email.clone();
        async move {
            assert_eq!(email, "test@example.com");
            cnt.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
    });

    // Dispatch event
    let event = UserRegistered {
        user_id: 42,
        email: "test@example.com".to_string(),
    };

    bus.dispatch(event).await.unwrap();

    assert_eq!(email_counter.load(Ordering::SeqCst), 1);
    assert_eq!(audit_counter.load(Ordering::SeqCst), 1);

    assert!(bus.has_listeners::<UserRegistered>());
    assert_eq!(bus.listener_count::<UserRegistered>(), 2);

    bus.clear_listeners::<UserRegistered>();
    assert!(!bus.has_listeners::<UserRegistered>());
    assert_eq!(bus.listener_count::<UserRegistered>(), 0);
}

#[test]
fn test_should_queue_event_job_serialization() {
    let order = OrderPlaced {
        order_id: "ORD-999".to_string(),
    };

    let job = syathir_event::QueuedEventJob {
        event_name: OrderPlaced::event_name().to_string(),
        payload: serde_json::to_string(&order).unwrap(),
    };

    assert_eq!(job.job_name(), "syathir::event::queued_job");
    let serialized = job.serialize_payload().unwrap();
    assert!(!serialized.is_empty());
    let deserialized: syathir_event::QueuedEventJob = serde_json::from_str(&serialized).unwrap();
    assert_eq!(deserialized.event_name, "order.placed");
}

#[tokio::test]
async fn test_queued_event_job_from_event_and_dispatcher() {
    let order = OrderPlaced {
        order_id: "ORD-ABC".to_string(),
    };

    let job = syathir_event::QueuedEventJob::from_event(&order).unwrap();
    assert_eq!(job.event_name, "order.placed");

    let received = Arc::new(std::sync::Mutex::new(String::new()));
    let received_clone = received.clone();

    syathir_event::set_queued_event_dispatcher(move |name, payload| {
        let rec = received_clone.clone();
        let name_str = name.to_string();
        let payload_str = payload.to_string();
        async move {
            *rec.lock().unwrap() = format!("{name_str}:{payload_str}");
            Ok(())
        }
    });

    job.handle().await.unwrap();

    let value = received.lock().unwrap().clone();
    assert!(value.starts_with("order.placed:{\"order_id\":\"ORD-ABC\"}"));
}
