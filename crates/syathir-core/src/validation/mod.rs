#[cfg(feature = "http")]
mod form_request;
pub mod password;
#[cfg(feature = "http")]
pub use form_request::{FormReq, FormRequest, FormRequestRejection};
pub use password::Password;
pub use regex::Regex;
pub use validator;
pub use validator::{Validate, ValidationError, ValidationErrors};

#[cfg(feature = "http")]
mod extractors;
#[cfg(feature = "http")]
pub use extractors::{
    PathId, Validated, ValidatedForm, ValidatedJson, ValidatedPath, ValidatedQuery,
    ValidationRejection,
};

use serde_json::{Map, Value};

/// Validates that an integer identifier is strictly positive (`>= 1`).
pub fn validate_positive_id(value: i64) -> std::result::Result<(), ValidationError> {
    if value >= 1 {
        Ok(())
    } else {
        let mut err = ValidationError::new("positive_id");
        err.message = Some(std::borrow::Cow::Borrowed("must be a positive integer (>= 1)"));
        Err(err)
    }
}

/// Validates that a floating-point number is finite (rejects `NaN` and `±Infinity`).
pub fn validate_finite_f64(value: f64) -> std::result::Result<(), ValidationError> {
    if value.is_finite() {
        Ok(())
    } else {
        let mut err = ValidationError::new("finite");
        err.message = Some(std::borrow::Cow::Borrowed("must be a finite number"));
        Err(err)
    }
}

/// Validates that a floating-point number is finite and non-negative (`>= 0.0`).
pub fn validate_non_negative_f64(value: f64) -> std::result::Result<(), ValidationError> {
    if value.is_finite() && value >= 0.0 {
        Ok(())
    } else {
        let mut err = ValidationError::new("non_negative");
        err.message = Some(std::borrow::Cow::Borrowed("must be finite and >= 0"));
        Err(err)
    }
}

/// Validates that a floating-point number is finite and strictly positive (`> 0.0`).
pub fn validate_positive_f64(value: f64) -> std::result::Result<(), ValidationError> {
    if value.is_finite() && value > 0.0 {
        Ok(())
    } else {
        let mut err = ValidationError::new("positive");
        err.message = Some(std::borrow::Cow::Borrowed("must be finite and > 0"));
        Err(err)
    }
}

/// Validates `value` against `pattern`, caching the compiled [`Regex`] in `cache`.
pub fn validate_regex_once(
    value: &str,
    cache: &std::sync::OnceLock<Option<Regex>>,
    pattern: &str,
    code: &'static str,
) -> std::result::Result<(), ValidationError> {
    let compiled = cache.get_or_init(|| Regex::new(pattern).ok());
    if compiled.as_ref().is_some_and(|re| re.is_match(value)) {
        Ok(())
    } else {
        let mut err = ValidationError::new(code);
        err.message = Some(std::borrow::Cow::Borrowed("invalid format"));
        Err(err)
    }
}

#[derive(Debug, Default, Clone)]
pub struct ValidationBag {
    errors: std::collections::BTreeMap<String, Vec<String>>,
}

impl ValidationBag {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add(&mut self, field: impl Into<String>, message: impl Into<String>) -> &mut Self {
        self.errors
            .entry(field.into())
            .or_default()
            .push(message.into());
        self
    }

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

    pub fn require_non_empty(&mut self, field: impl Into<String>, value: &str) -> &mut Self {
        let field = field.into();
        if value.trim().is_empty() {
            let msg = format!("The {field} field is required.");
            self.add(field, msg);
        }
        self
    }

    pub fn min_len(&mut self, field: impl Into<String>, value: &str, min: usize) -> &mut Self {
        let field = field.into();
        if value.chars().count() < min {
            let msg = format!("The {field} must be at least {min} characters.");
            self.add(field, msg);
        }
        self
    }

    pub fn max_len(&mut self, field: impl Into<String>, value: &str, max: usize) -> &mut Self {
        let field = field.into();
        if value.chars().count() > max {
            let msg = format!("The {field} may not be greater than {max} characters.");
            self.add(field, msg);
        }
        self
    }

    pub fn positive_id(&mut self, field: impl Into<String>, value: i64) -> &mut Self {
        let field = field.into();
        if value < 1 {
            let msg = format!("The {field} must be a positive integer (>= 1).");
            self.add(field, msg);
        }
        self
    }

    pub fn range_i64(
        &mut self,
        field: impl Into<String>,
        value: i64,
        min: i64,
        max: i64,
    ) -> &mut Self {
        let field = field.into();
        if value < min || value > max {
            let msg = format!("The {field} must be between {min} and {max}.");
            self.add(field, msg);
        }
        self
    }

    pub fn range_f64(
        &mut self,
        field: impl Into<String>,
        value: f64,
        min: f64,
        max: f64,
    ) -> &mut Self {
        let field = field.into();
        if !value.is_finite() || value < min || value > max {
            let msg = format!("The {field} must be a finite number between {min} and {max}.");
            self.add(field, msg);
        }
        self
    }

    pub fn is_empty(&self) -> bool {
        self.errors.is_empty()
    }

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

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::OnceLock;

    #[test]
    fn test_validate_regex_once_accepts_rejects_and_fails_closed() {
        static VALID_CACHE: OnceLock<Option<Regex>> = OnceLock::new();
        assert!(validate_regex_once("INV-001", &VALID_CACHE, "^[A-Z0-9-]+$", "regex").is_ok());
        assert!(validate_regex_once("bad space", &VALID_CACHE, "^[A-Z0-9-]+$", "regex").is_err());

        static INVALID_CACHE: OnceLock<Option<Regex>> = OnceLock::new();
        assert!(validate_regex_once("abc", &INVALID_CACHE, "[", "regex").is_err());
    }
}
