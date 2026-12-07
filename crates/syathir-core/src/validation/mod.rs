#[cfg(feature = "http")]
mod form_request;
pub mod password;
#[cfg(feature = "http")]
pub use form_request::{FormReq, FormRequest, FormRequest as RequestGuard, FormRequestRejection};
pub use password::Password;
pub use validator;
pub use validator::{Validate, ValidationError, ValidationErrors};

#[cfg(feature = "http")]
mod extractors;
#[cfg(feature = "http")]
pub use extractors::{Validated, ValidatedForm, ValidatedJson, ValidatedPath, ValidatedQuery, ValidationRejection};

use serde_json::{Map, Value};

#[derive(Debug, Default, Clone)]
pub struct ValidationBag {
    errors: std::collections::BTreeMap<String, Vec<String>>,
}

impl ValidationBag {
    pub fn new() -> Self {
        Self::default()
    }

    /// Record an error message for `field`.
    pub fn add(&mut self, field: impl Into<String>, message: impl Into<String>) -> &mut Self {
        self.errors
            .entry(field.into())
            .or_default()
            .push(message.into());
        self
    }

    /// Record `message` on `field` when `condition` is `false`.
    pub fn check(
        &mut self,
        field: impl Into<String>,
        condition: bool,
        message: impl Into<String>,
    ) -> &mut Self {
        if !condition {
            self.add(field, message);
        }
        self
    }

    /// Require `value.trim()` to be non-empty.
    pub fn require_non_empty(&mut self, field: impl Into<String>, value: &str) -> &mut Self {
        let field = field.into();
        if value.trim().is_empty() {
            let msg = format!("The {field} field is required.");
            self.add(field, msg);
        }
        self
    }

    /// Require `value.chars().count() >= min`.
    pub fn min_len(&mut self, field: impl Into<String>, value: &str, min: usize) -> &mut Self {
        let field = field.into();
        if value.chars().count() < min {
            let msg = format!("The {field} must be at least {min} characters.");
            self.add(field, msg);
        }
        self
    }

    /// Require `value.chars().count() <= max`.
    pub fn max_len(&mut self, field: impl Into<String>, value: &str, max: usize) -> &mut Self {
        let field = field.into();
        if value.chars().count() > max {
            let msg = format!("The {field} may not be greater than {max} characters.");
            self.add(field, msg);
        }
        self
    }

    /// Returns `true` if no validation errors have been recorded.
    pub fn is_empty(&self) -> bool {
        self.errors.is_empty()
    }

    /// Finalize validation: returns `Ok(())` if clean, or `Err(ValidationRejection)` (HTTP 422).
    pub fn finish(self) -> Result<(), ValidationRejection> {
        if self.errors.is_empty() {
            return Ok(());
        }
        let mut map = Map::new();
        for (field, msgs) in self.errors {
            map.insert(field, Value::Array(msgs.into_iter().map(Value::String).collect()));
        }
        Err(ValidationRejection {
            message: "The given data was invalid.".into(),
            errors: map,
        })
    }
}

