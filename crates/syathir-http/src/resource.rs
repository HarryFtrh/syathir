//! API Resource — API resource transformers (conditional attrs, wrap, collection, pagination).
//!
//! Most Rust stacks stop at `Serialize`. Syathir adds presentation layer.

use serde::Serialize;
use serde_json::{json, Map, Value};

/// Build a JSON object with conditional `when` / `merge` helpers.
#[derive(Debug, Default, Clone)]
pub struct ResourceObject {
    map: Map<String, Value>,
}

impl ResourceObject {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn put(mut self, key: impl Into<String>, value: impl Serialize) -> Self {
        let key_str = key.into();
        let val = serde_json::to_value(value).unwrap_or_else(|e| {
            tracing::warn!(key = %key_str, error = %e, "Failed to serialize ResourceObject field value; falling back to null");
            Value::Null
        });
        self.map.insert(key_str, val);
        self
    }

    /// Try to put a field, returning an error if serialization fails.
    pub fn try_put(
        mut self,
        key: impl Into<String>,
        value: impl Serialize,
    ) -> std::result::Result<Self, serde_json::Error> {
        let val = serde_json::to_value(value)?;
        self.map.insert(key.into(), val);
        Ok(self)
    }

    /// Include `key` only when `cond` is true.
    pub fn when(self, cond: bool, key: impl Into<String>, value: impl Serialize) -> Self {
        if cond {
            self.put(key, value)
        } else {
            self
        }
    }

    /// Lazily compute and include `key` only when `cond` is true.
    pub fn when_with<F, V>(self, cond: bool, key: impl Into<String>, f: F) -> Self
    where
        F: FnOnce() -> V,
        V: Serialize,
    {
        if cond {
            self.put(key, f())
        } else {
            self
        }
    }

    /// Include `key` with value `val` only if `opt` is `Some(val)`.
    pub fn when_some<V: Serialize>(self, key: impl Into<String>, opt: Option<V>) -> Self {
        if let Some(val) = opt {
            self.put(key, val)
        } else {
            self
        }
    }

    /// Include `key` only when `cond` is false.
    pub fn when_not(self, cond: bool, key: impl Into<String>, value: impl Serialize) -> Self {
        if !cond {
            self.put(key, value)
        } else {
            self
        }
    }

    /// Lazily compute and include `key` when `is_loaded` is true (e.g. relation loaded).
    pub fn when_loaded<F, V>(self, is_loaded: bool, key: impl Into<String>, f: F) -> Self
    where
        F: FnOnce() -> V,
        V: Serialize,
    {
        if is_loaded {
            self.put(key, f())
        } else {
            self
        }
    }

    /// Include `key` with value `val` only if `opt` is `Some(val)` (alias for `when_some`).
    pub fn when_has<V: Serialize>(self, key: impl Into<String>, opt: Option<V>) -> Self {
        self.when_some(key, opt)
    }

    /// Merge another object’s fields.
    pub fn merge(mut self, other: ResourceObject) -> Self {
        for (k, v) in other.map {
            self.map.insert(k, v);
        }
        self
    }

    pub fn into_value(self) -> Value {
        Value::Object(self.map)
    }
}

impl From<Map<String, Value>> for ResourceObject {
    fn from(map: Map<String, Value>) -> Self {
        Self { map }
    }
}

impl FromIterator<(String, Value)> for ResourceObject {
    fn from_iter<T: IntoIterator<Item = (String, Value)>>(iter: T) -> Self {
        Self {
            map: iter.into_iter().collect(),
        }
    }
}

impl From<ResourceObject> for Value {
    fn from(obj: ResourceObject) -> Self {
        obj.into_value()
    }
}

impl Serialize for ResourceObject {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.map.serialize(serializer)
    }
}

impl axum::response::IntoResponse for ResourceObject {
    fn into_response(self) -> axum::response::Response {
        axum::Json(self.map).into_response()
    }
}

/// Transform a domain model into a presentation resource.
pub trait Resource: Sized {
    type Model;

    fn to_object(model: &Self::Model) -> ResourceObject;

    fn one(model: &Self::Model) -> Value {
        Self::to_object(model).into_value()
    }

    fn collection<'a>(models: impl IntoIterator<Item = &'a Self::Model>) -> Value
    where
        Self::Model: 'a,
    {
        Value::Array(models.into_iter().map(|m| Self::one(m)).collect())
    }

    /// `collection` wrap: `{ "data": [...] }`.
    fn wrap_collection<'a>(models: impl IntoIterator<Item = &'a Self::Model>) -> Value
    where
        Self::Model: 'a,
    {
        json!({ "data": Self::collection(models) })
    }

    fn wrap_one(model: &Self::Model) -> Value {
        json!({ "data": Self::one(model) })
    }

    /// Wrap models with pagination metadata: `{ "data": [...], "meta": { ... } }`.
    fn paginated<'a>(
        models: impl IntoIterator<Item = &'a Self::Model>,
        meta: PaginationMeta,
    ) -> Value
    where
        Self::Model: 'a,
    {
        json!({
            "data": Self::collection(models),
            "meta": meta,
        })
    }
}

/// Query parameters for pagination (`?page=1&per_page=20`).
#[derive(Debug, Clone, serde::Deserialize)]
pub struct PaginationQuery {
    #[serde(default = "default_page")]
    pub page: u64,
    #[serde(default = "default_per_page")]
    pub per_page: u64,
}

fn default_page() -> u64 {
    1
}

fn default_per_page() -> u64 {
    20
}

impl Default for PaginationQuery {
    fn default() -> Self {
        Self {
            page: 1,
            per_page: 20,
        }
    }
}

impl PaginationQuery {
    pub fn offset(&self) -> u64 {
        if self.page <= 1 {
            0
        } else {
            (self.page - 1).saturating_mul(self.per_page)
        }
    }

    pub fn limit(&self) -> u64 {
        self.per_page
    }

    /// Returns `per_page` clamped to a safe maximum (default: 100) to prevent
    /// volumetric memory exhaustion attacks from malicious `?per_page=9999999`.
    pub fn safe_limit(&self) -> u64 {
        self.limit_capped(100)
    }

    /// Returns `per_page` clamped to a custom maximum limit.
    pub fn limit_capped(&self, max_limit: u64) -> u64 {
        self.per_page.clamp(1, max_limit.max(1))
    }

    /// Returns the offset computed with `safe_limit()`.
    pub fn safe_offset(&self) -> u64 {
        self.safe_offset_capped(100)
    }

    /// Returns the offset computed with a custom maximum limit.
    pub fn safe_offset_capped(&self, max_limit: u64) -> u64 {
        let per_page = self.limit_capped(max_limit);
        if self.page <= 1 {
            0
        } else {
            (self.page - 1).saturating_mul(per_page)
        }
    }
}

/// Metadata describing a paginated list.
#[derive(Debug, Clone, Serialize, serde::Deserialize)]
pub struct PaginationMeta {
    pub page: u64,
    pub per_page: u64,
    pub total: u64,
    pub total_pages: u64,
}

impl PaginationMeta {
    pub fn new(page: u64, per_page: u64, total: u64) -> Self {
        let safe_page = page.max(1);
        let per_page = if per_page == 0 { 1 } else { per_page };
        let total_pages = total.div_ceil(per_page);
        Self {
            page: safe_page,
            per_page,
            total,
            total_pages,
        }
    }

    pub fn has_next_page(&self) -> bool {
        self.page < self.total_pages
    }

    pub fn has_prev_page(&self) -> bool {
        self.page > 1
    }

    pub fn next_page(&self) -> Option<u64> {
        if self.has_next_page() {
            Some(self.page + 1)
        } else {
            None
        }
    }

    pub fn prev_page(&self) -> Option<u64> {
        if self.has_prev_page() {
            Some(self.page - 1)
        } else {
            None
        }
    }
}

/// Standard envelope for paginated resource responses.
#[derive(Debug, Clone, Serialize, serde::Deserialize)]
pub struct PaginatedResponse<T> {
    pub data: Vec<T>,
    pub meta: PaginationMeta,
}

impl<T> PaginatedResponse<T> {
    pub fn new(data: Vec<T>, meta: PaginationMeta) -> Self {
        Self { data, meta }
    }
}

impl<T: Serialize> axum::response::IntoResponse for PaginatedResponse<T> {
    fn into_response(self) -> axum::response::Response {
        axum::Json(self).into_response()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct User {
        id: i64,
        email: String,
        secret: String,
        admin: bool,
    }

    struct UserResource;

    impl Resource for UserResource {
        type Model = User;

        fn to_object(m: &User) -> ResourceObject {
            ResourceObject::new()
                .put("id", m.id)
                .put("email", &m.email)
                .when(m.admin, "role", "admin")
                .when(false, "secret", &m.secret)
        }
    }

    #[test]
    fn when_hides_secret_and_shows_admin_role() {
        let u = User {
            id: 1,
            email: "a@b.c".into(),
            secret: "x".into(),
            admin: true,
        };
        let v = UserResource::one(&u);
        assert_eq!(v["email"], "a@b.c");
        assert_eq!(v["role"], "admin");
        assert!(v.get("secret").is_none());
    }

    #[test]
    fn pagination_meta_calculation() {
        let meta = PaginationMeta::new(1, 20, 45);
        assert_eq!(meta.total_pages, 3);
        assert_eq!(meta.page, 1);
        assert_eq!(meta.total, 45);
        assert!(meta.has_next_page());
        assert!(!meta.has_prev_page());
        assert_eq!(meta.next_page(), Some(2));
        assert_eq!(meta.prev_page(), None);

        let mid = PaginationMeta::new(2, 20, 45);
        assert!(mid.has_next_page());
        assert!(mid.has_prev_page());
        assert_eq!(mid.next_page(), Some(3));
        assert_eq!(mid.prev_page(), Some(1));

        let last = PaginationMeta::new(3, 20, 45);
        assert!(!last.has_next_page());
        assert!(last.has_prev_page());
        assert_eq!(last.next_page(), None);
        assert_eq!(last.prev_page(), Some(2));

        let zero_page = PaginationMeta::new(0, 20, 45);
        assert_eq!(zero_page.page, 1);

        let obj = ResourceObject::new()
            .when_with(true, "computed", || 42)
            .when_with(false, "skipped", || -> i32 { panic!("should not be called") })
            .when_not(false, "not_flag", "included")
            .when_not(true, "not_flag_skip", "excluded")
            .when_loaded(true, "posts", || vec!["post1", "post2"])
            .when_loaded(false, "comments", || -> Vec<&str> { panic!("not loaded") })
            .when_has("extra", Some("present"))
            .when_has::<String>("missing_extra", None)
            .when_some("bio", Some("Rust Engineer"))
            .when_some::<String>("avatar", None)
            .into_value();
        assert_eq!(obj["computed"], 42);
        assert_eq!(obj["not_flag"], "included");
        assert!(obj.get("not_flag_skip").is_none());
        assert_eq!(obj["posts"][0], "post1");
        assert!(obj.get("comments").is_none());
        assert_eq!(obj["extra"], "present");
        assert!(obj.get("missing_extra").is_none());
        assert_eq!(obj["bio"], "Rust Engineer");
        assert!(obj.get("avatar").is_none());
        assert!(obj.get("skipped").is_none());

        // Test FromIterator and From<ResourceObject> for Value
        let from_iter = ResourceObject::from_iter(vec![
            ("key1".to_string(), serde_json::json!("val1")),
            ("key2".to_string(), serde_json::json!(100)),
        ]);
        let val: serde_json::Value = from_iter.into();
        assert_eq!(val["key1"], "val1");
        assert_eq!(val["key2"], 100);
    }

    #[test]
    fn pagination_query_safe_limits_and_overflow_protection() {
        let q = PaginationQuery {
            page: 3,
            per_page: 500,
        };
        assert_eq!(q.limit(), 500);
        assert_eq!(q.safe_limit(), 100);
        assert_eq!(q.safe_offset(), 200);

        // Near overflow check
        let huge = PaginationQuery {
            page: u64::MAX,
            per_page: u64::MAX,
        };
        // Does not panic or overflow
        let _ = huge.offset();
        let _ = huge.safe_offset();
    }

    #[test]
    fn test_resource_collection_and_wrap() {
        let users = vec![
            User {
                id: 1,
                email: "alice@example.com".into(),
                secret: "s1".into(),
                admin: true,
            },
            User {
                id: 2,
                email: "bob@example.com".into(),
                secret: "s2".into(),
                admin: false,
            },
        ];
        let coll = UserResource::collection(&users);
        assert_eq!(coll.as_array().unwrap().len(), 2);
        assert_eq!(coll[0]["email"], "alice@example.com");
        assert_eq!(coll[0]["role"], "admin");
        assert_eq!(coll[1]["email"], "bob@example.com");
        assert!(coll[1].get("role").is_none());

        let wrapped = UserResource::wrap_collection(&users);
        assert!(wrapped.get("data").is_some());
        assert_eq!(wrapped["data"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn test_resource_try_put_and_merge() {
        let obj1 = ResourceObject::new()
            .try_put("name", "Syathir")
            .unwrap()
            .try_put("version", 1)
            .unwrap();
        let obj2 = ResourceObject::new()
            .try_put("framework", true)
            .unwrap();

        let merged = obj1.merge(obj2).into_value();
        assert_eq!(merged["name"], "Syathir");
        assert_eq!(merged["version"], 1);
        assert_eq!(merged["framework"], true);
    }

    #[test]
    fn test_resource_paginate_response_shape() {
        let users = vec![
            User {
                id: 10,
                email: "charlie@example.com".into(),
                secret: "s3".into(),
                admin: false,
            },
        ];
        let meta = PaginationMeta::new(1, 10, 1);
        let paginated = UserResource::paginated(&users, meta);
        assert!(paginated.get("data").is_some());
        assert!(paginated.get("meta").is_some());
        assert_eq!(paginated["data"].as_array().unwrap().len(), 1);
        assert_eq!(paginated["meta"]["total"], 1);
        assert_eq!(paginated["meta"]["page"], 1);
        assert_eq!(paginated["meta"]["per_page"], 10);
    }
}
