use serde::Serialize;
use serde_json::{json, Map, Value};

/// `ResourceObject` type for resource.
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

    pub fn try_put(
        mut self,
        key: impl Into<String>,
        value: impl Serialize,
    ) -> std::result::Result<Self, serde_json::Error> {
        let val = serde_json::to_value(value)?;
        self.map.insert(key.into(), val);
        Ok(self)
    }

    pub fn when(self, cond: bool, key: impl Into<String>, value: impl Serialize) -> Self {
        if cond {
            self.put(key, value)
        } else {
            self
        }
    }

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

    pub fn when_some<V: Serialize>(self, key: impl Into<String>, opt: Option<V>) -> Self {
        if let Some(val) = opt {
            self.put(key, val)
        } else {
            self
        }
    }

    pub fn when_not(self, cond: bool, key: impl Into<String>, value: impl Serialize) -> Self {
        if !cond {
            self.put(key, value)
        } else {
            self
        }
    }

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

    pub fn when_has<V: Serialize>(self, key: impl Into<String>, opt: Option<V>) -> Self {
        self.when_some(key, opt)
    }

    pub fn merge(mut self, other: Self) -> Self {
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

/// Trait defining `Resource` behavior for resource.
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

    fn wrap_collection<'a>(models: impl IntoIterator<Item = &'a Self::Model>) -> Value
    where
        Self::Model: 'a,
    {
        json!({ "data": Self::collection(models) })
    }

    fn paginated<'a>(
        models: impl IntoIterator<Item = &'a Self::Model>,
        meta: crate::pagination::PaginationMeta,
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

pub use crate::pagination::{PaginatedResponse, PaginationMeta};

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
        assert_eq!(meta.last_page, 3);
        assert_eq!(meta.current_page, 1);
        assert_eq!(meta.total, 45);
        assert_eq!(meta.from, Some(1));
        assert_eq!(meta.to, Some(20));

        let mid = PaginationMeta::new(2, 20, 45);
        assert_eq!(mid.from, Some(21));
        assert_eq!(mid.to, Some(40));

        let last = PaginationMeta::new(3, 20, 45);
        assert_eq!(last.from, Some(41));
        assert_eq!(last.to, Some(45));

        let zero_page = PaginationMeta::new(0, 20, 45);
        assert_eq!(zero_page.current_page, 1);

        let obj = ResourceObject::new()
            .when_with(true, "computed", || 42)
            .when_with(false, "skipped", || -> i32 {
                panic!("should not be called")
            })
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

        let from_iter = ResourceObject::from_iter(vec![
            ("key1".to_string(), serde_json::json!("val1")),
            ("key2".to_string(), serde_json::json!(100)),
        ]);
        let val: serde_json::Value = from_iter.into();
        assert_eq!(val["key1"], "val1");
        assert_eq!(val["key2"], 100);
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
        let obj2 = ResourceObject::new().try_put("framework", true).unwrap();

        let merged = obj1.merge(obj2).into_value();
        assert_eq!(merged["name"], "Syathir");
        assert_eq!(merged["version"], 1);
        assert_eq!(merged["framework"], true);
    }

    #[test]
    fn test_resource_paginate_response_shape() {
        let users = vec![User {
            id: 10,
            email: "charlie@example.com".into(),
            secret: "s3".into(),
            admin: false,
        }];
        let meta = PaginationMeta::new(1, 10, 1);
        let paginated = UserResource::paginated(&users, meta);
        assert!(paginated.get("data").is_some());
        assert!(paginated.get("meta").is_some());
        assert_eq!(paginated["data"].as_array().unwrap().len(), 1);
        assert_eq!(paginated["meta"]["total"], 1);
        assert_eq!(paginated["meta"]["current_page"], 1);
        assert_eq!(paginated["meta"]["per_page"], 10);
    }
}
