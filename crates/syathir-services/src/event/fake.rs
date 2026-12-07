//! Testing fake for Domain Event Bus (`EventFake` / `Event::fake()`).

use crate::event::bus::EventBus;
use crate::event::Event;
use std::sync::Arc;

/// Event testing fake allowing assertions on dispatched domain events.
#[derive(Clone)]
pub struct EventFake {
    inner: EventBus,
}

impl Default for EventFake {
    fn default() -> Self {
        Self::new()
    }
}

impl EventFake {
    /// Create a new Event testing fake with recording mode pre-activated.
    pub fn new() -> Self {
        let bus = EventBus::new();
        bus.fake();
        Self { inner: bus }
    }

    /// Access the underlying configured EventBus.
    pub fn bus(&self) -> &EventBus {
        &self.inner
    }

    /// Dispatch an event through the fake bus.
    pub async fn dispatch<E: Event>(&self, event: E) -> syathir_core::Result<()> {
        self.inner.dispatch(event).await
    }

    /// Assert that an event of type E was dispatched.
    pub fn assert_dispatched<E: Event>(&self) {
        self.inner.assert_dispatched::<E>();
    }

    /// Assert that an event of type E was NOT dispatched.
    pub fn assert_not_dispatched<E: Event>(&self) {
        self.inner.assert_not_dispatched::<E>();
    }

    /// Assert that an event of type E was dispatched exactly `times` times.
    pub fn assert_dispatched_times<E: Event>(&self, times: usize) {
        self.inner.assert_dispatched_times::<E>(times);
    }

    /// Assert that no events were dispatched.
    pub fn assert_nothing_dispatched(&self) {
        self.inner.assert_nothing_dispatched();
    }

    /// Retrieve recorded events of type E.
    pub fn dispatched_events<E: Event>(&self) -> Vec<Arc<E>> {
        self.inner.dispatched_events::<E>()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::{Deserialize, Serialize};

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    struct OrderPlaced {
        order_id: u64,
    }

    impl Event for OrderPlaced {
        fn event_name() -> &'static str {
            "order.placed"
        }
    }

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    struct PaymentReceived {
        amount: u64,
    }

    impl Event for PaymentReceived {
        fn event_name() -> &'static str {
            "payment.received"
        }
    }

    #[tokio::test]
    async fn test_event_fake_lifecycle_and_assertions() {
        let fake = EventFake::new();
        fake.assert_nothing_dispatched();

        fake.dispatch(OrderPlaced { order_id: 101 }).await.unwrap();
        fake.dispatch(OrderPlaced { order_id: 102 }).await.unwrap();

        fake.assert_dispatched::<OrderPlaced>();
        fake.assert_dispatched_times::<OrderPlaced>(2);
        fake.assert_not_dispatched::<PaymentReceived>();

        let orders = fake.dispatched_events::<OrderPlaced>();
        assert_eq!(orders.len(), 2);
        assert_eq!(orders[0].order_id, 101);
        assert_eq!(orders[1].order_id, 102);
    }
}
