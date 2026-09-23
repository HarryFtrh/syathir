//! Domain event contract.

/// Trait implemented by any message dispatched through the Event Bus.
pub trait Event: Send + Sync + 'static {
    /// Distinct identifier for this event type.
    fn event_name() -> &'static str;
}
