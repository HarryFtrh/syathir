//! Password complexity and NIST SP 800-63B validation rule builder.

use std::borrow::Cow;
use validator::ValidationError;

/// Configurable password policy builder for robust authentication validation.
#[derive(Debug, Clone)]
pub struct Password {
    min_length: usize,
    max_length: Option<usize>,
    require_uppercase: bool,
    require_lowercase: bool,
    require_numbers: bool,
    require_symbols: bool,
}

impl Default for Password {
    fn default() -> Self {
        Self {
            min_length: 8,
            max_length: None,
            require_uppercase: false,
            require_lowercase: false,
            require_numbers: false,
            require_symbols: false,
        }
    }
}

impl Password {
    /// Create a new password rule with default minimum length 8 (NIST SP 800-63B standard).
    pub fn new() -> Self {
        Self::default()
    }

    /// Set minimum character length (default: 8).
    pub fn min(mut self, min: usize) -> Self {
        self.min_length = min;
        self
    }

    /// Set optional maximum character length (e.g. 128 to prevent Denial-of-Service via huge hashes).
    pub fn max(mut self, max: usize) -> Self {
        self.max_length = Some(max);
        self
    }

    /// Require at least one uppercase letter (A-Z) and one lowercase letter (a-z).
    pub fn mixed_case(mut self) -> Self {
        self.require_uppercase = true;
        self.require_lowercase = true;
        self
    }

    /// Require at least one numerical digit (0-9).
    pub fn numbers(mut self) -> Self {
        self.require_numbers = true;
        self
    }

    /// Require at least one special symbol / punctuation character.
    pub fn symbols(mut self) -> Self {
        self.require_symbols = true;
        self
    }

    /// Validate the given password against the configured policy.
    pub fn validate(&self, password: &str) -> std::result::Result<(), ValidationError> {
        let count = password.chars().count();
        if count < self.min_length {
            let mut err = ValidationError::new("password_too_short");
            err.message = Some(Cow::Owned(format!(
                "Password must be at least {} characters",
                self.min_length
            )));
            return Err(err);
        }

        if let Some(max) = self.max_length {
            if count > max {
                let mut err = ValidationError::new("password_too_long");
                err.message = Some(Cow::Owned(format!(
                    "Password cannot exceed {} characters",
                    max
                )));
                return Err(err);
            }
        }

        if self.require_uppercase && !password.chars().any(|c| c.is_uppercase()) {
            let mut err = ValidationError::new("password_missing_uppercase");
            err.message = Some(Cow::Borrowed("Password must contain at least one uppercase letter"));
            return Err(err);
        }

        if self.require_lowercase && !password.chars().any(|c| c.is_lowercase()) {
            let mut err = ValidationError::new("password_missing_lowercase");
            err.message = Some(Cow::Borrowed("Password must contain at least one lowercase letter"));
            return Err(err);
        }

        if self.require_numbers && !password.chars().any(|c| c.is_numeric()) {
            let mut err = ValidationError::new("password_missing_number");
            err.message = Some(Cow::Borrowed("Password must contain at least one numeric digit"));
            return Err(err);
        }

        if self.require_symbols && !password.chars().any(|c| c.is_ascii_punctuation() || (!c.is_alphanumeric() && !c.is_whitespace())) {
            let mut err = ValidationError::new("password_missing_symbol");
            err.message = Some(Cow::Borrowed("Password must contain at least one symbol or special character"));
            return Err(err);
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_password_default_and_min() {
        let rule = Password::new().min(10);
        assert!(rule.validate("short").is_err());
        assert!(rule.validate("1234567890").is_ok());
    }

    #[test]
    fn test_password_mixed_case() {
        let rule = Password::new().mixed_case();
        assert!(rule.validate("lowercase").is_err());
        assert!(rule.validate("UPPERCASE").is_err());
        assert!(rule.validate("MixedCase1").is_ok());
    }

    #[test]
    fn test_password_numbers_and_symbols() {
        let rule = Password::new().numbers().symbols();
        assert!(rule.validate("OnlyLetters!").is_err()); // missing number
        assert!(rule.validate("Letters12345").is_err()); // missing symbol
        assert!(rule.validate("Safe@12345").is_ok());
    }

    #[test]
    fn test_password_max_length() {
        let rule = Password::new().max(16);
        assert!(rule.validate("short_pass").is_ok());
        assert!(rule.validate("extremely_long_password_over_16").is_err());
    }
}
