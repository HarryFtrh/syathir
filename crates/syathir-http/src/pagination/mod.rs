//! Standardized pagination, sorting, and filtering components.

pub mod params;
pub mod response;

pub use params::{PaginationParams, SortDirection};
pub use response::{PaginatedResponse, PaginationMeta};

#[cfg(test)]
mod tests {
    use super::*;
    use axum::extract::FromRequestParts;
    use axum::http::Request;

    #[tokio::test]
    async fn test_pagination_params_parsing() {
        let req = Request::builder()
            .uri("/api/orders?page=2&per_page=20&sort=-created_at&filter[status]=active&filter[customer]=PT+Maju")
            .body(())
            .unwrap();
        let (mut parts, _) = req.into_parts();

        let params = PaginationParams::from_request_parts(&mut parts, &())
            .await
            .unwrap();

        assert_eq!(params.page, 2);
        assert_eq!(params.per_page, 20);
        assert_eq!(params.offset(), 20);
        assert_eq!(params.limit(), 20);
        assert_eq!(params.sort.as_deref(), Some("created_at"));
        assert_eq!(params.direction, SortDirection::Desc);
        assert_eq!(params.filter_val("status"), Some("active"));
        assert_eq!(params.filter_val("customer"), Some("PT Maju"));
    }

    #[test]
    fn test_paginated_response_meta() {
        let items = vec!["a", "b", "c"];
        let resp = PaginatedResponse::new(items, 1, 10, 25);
        assert_eq!(resp.meta.current_page, 1);
        assert_eq!(resp.meta.per_page, 10);
        assert_eq!(resp.meta.total, 25);
        assert_eq!(resp.meta.last_page, 3);
        assert_eq!(resp.meta.from, Some(1));
        assert_eq!(resp.meta.to, Some(3));
    }

    #[test]
    fn test_rfc8288_link_header_generation() {
        let meta = PaginationMeta {
            current_page: 2,
            per_page: 10,
            total: 50,
            last_page: 5,
            from: Some(11),
            to: Some(20),
        };

        let link = meta.to_rfc8288_link_header("https://api.example.com/items");
        assert!(link.contains("<https://api.example.com/items?page=1>; rel=\"first\""));
        assert!(link.contains("<https://api.example.com/items?page=1>; rel=\"prev\""));
        assert!(link.contains("<https://api.example.com/items?page=3>; rel=\"next\""));
        assert!(link.contains("<https://api.example.com/items?page=5>; rel=\"last\""));
    }
}
