//! `UserResource` API response transformer generated from `schema.syathir`.

use super::models::User;
use syathir::resource::{Resource, ResourceObject};

pub struct UserResource;

impl Resource for UserResource {
    type Model = User;

    fn to_object(model: &Self::Model) -> ResourceObject {
        ResourceObject::new()
            .put("id", model.id)
            .put("tenant_id", model.tenant_id)
            .put("email", &model.email)
            .put("name", &model.name)
            .put("role", model.role)
            .put("is_active", model.is_active)
            .put("created_at", model.created_at)
            .put("updated_at", model.updated_at)
    }
}
