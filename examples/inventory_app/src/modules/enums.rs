//! Shared domain enums generated from `schema.syathir`.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Role {
    Admin,
    User,
    Auditor,
}

impl Role {
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Admin => "Admin",
            Self::User => "User",
            Self::Auditor => "Auditor",
        }
    }
}

impl std::str::FromStr for Role {
    type Err = syathir::core::SyathirError;

    fn from_str(s: &str) -> std::result::Result<Self, Self::Err> {
        match s {
            "Admin" => Ok(Self::Admin),
            "User" => Ok(Self::User),
            "Auditor" => Ok(Self::Auditor),
            other => Err(syathir::core::SyathirError::Validation(format!(
                "Invalid Role variant `{other}`"
            ))),
        }
    }
}

impl syathir::orm::FromRowValue for Role {
    fn from_row_col(row: &syathir::orm::Row, col: &str) -> syathir::core::Result<Self> {
        let s = <String as syathir::orm::FromRowValue>::from_row_col(row, col)?;
        s.parse()
    }
}

impl syathir::orm::IntoParam for Role {
    fn into_param(self) -> syathir::orm::Value {
        syathir::orm::Value::String(Some(Box::new(self.as_str().to_string())))
    }
}
