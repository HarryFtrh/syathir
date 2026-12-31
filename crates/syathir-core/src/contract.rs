/// Trait defining `DomainEvent` behavior for contract.
pub trait DomainEvent: Send + Sync + 'static {
    fn event_name() -> &'static str
    where
        Self: Sized;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(serde::Serialize, serde::Deserialize)]
    struct OrderPlaced {
        order_id: String,
    }

    impl DomainEvent for OrderPlaced {
        fn event_name() -> &'static str {
            "order.placed"
        }
    }

    #[test]
    fn test_domain_event_contract() {
        assert_eq!(OrderPlaced::event_name(), "order.placed");
        let ev = OrderPlaced {
            order_id: "ord-123".to_string(),
        };
        assert_eq!(ev.order_id, "ord-123");
    }
}
