/// `RbacPolicy` type for rbac.
#[derive(Debug, Clone, Default)]
pub struct RbacPolicy {
    super_roles: Vec<String>,
}

pub(crate) fn permission_matches(pattern: &str, required: &str) -> bool {
    let g = pattern.trim();
    if g == "*" || g == required {
        return true;
    }
    if let Some(prefix) = g.strip_suffix(":*") {
        if !prefix.is_empty() {
            if let Some(rest) = required.strip_prefix(prefix) {
                return rest.starts_with(':') && rest.len() > 1;
            }
        }
    }
    false
}

/// `AbacContext` type for rbac.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AbacContext {
    pub user_id: Option<i64>,
    pub resource_owner_id: Option<i64>,
    pub attributes: std::collections::BTreeMap<String, serde_json::Value>,
}

impl AbacContext {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_user_id(mut self, user_id: i64) -> Self {
        self.user_id = Some(user_id);
        self
    }

    pub fn with_owner_id(mut self, owner_id: i64) -> Self {
        self.resource_owner_id = Some(owner_id);
        self
    }

    pub fn with_attr(mut self, key: impl Into<String>, value: serde_json::Value) -> Self {
        self.attributes.insert(key.into(), value);
        self
    }

    pub fn with_str_attr(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.attributes
            .insert(key.into(), serde_json::Value::String(value.into()));
        self
    }

    pub fn with_num_attr(mut self, key: impl Into<String>, value: f64) -> Self {
        self.attributes.insert(
            key.into(),
            serde_json::Number::from_f64(value)
                .map_or(serde_json::Value::Null, serde_json::Value::Number),
        );
        self
    }

    pub fn str_attr(&self, key: &str) -> Option<&str> {
        self.attributes.get(key).and_then(|v| v.as_str())
    }

    pub fn num_attr(&self, key: &str) -> Option<f64> {
        self.attributes.get(key).and_then(serde_json::Value::as_f64)
    }
}

/// `AbacRule` type for rbac.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct AbacRule {
    pub permission: String,
    #[serde(default)]
    pub max_numeric: std::collections::BTreeMap<String, f64>,
    #[serde(default)]
    pub allowed_values: std::collections::BTreeMap<String, Vec<String>>,
    #[serde(default)]
    pub require_owner_match: bool,
    #[serde(default)]
    pub forbid_owner_match: bool,
}

impl AbacRule {
    pub fn for_permission(permission: impl Into<String>) -> Self {
        Self {
            permission: permission.into(),
            max_numeric: std::collections::BTreeMap::new(),
            allowed_values: std::collections::BTreeMap::new(),
            require_owner_match: false,
            forbid_owner_match: false,
        }
    }

    pub fn with_max_numeric(mut self, key: impl Into<String>, max: f64) -> Self {
        self.max_numeric.insert(key.into(), max);
        self
    }

    pub fn with_allowed_values<I, S>(mut self, key: impl Into<String>, vals: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.allowed_values
            .insert(key.into(), vals.into_iter().map(Into::into).collect());
        self
    }

    pub fn require_owner(mut self) -> Self {
        self.require_owner_match = true;
        self
    }

    /// Enforce maker-checker / Segregation of Duties: fail closed unless both `user_id` and
    /// `resource_owner_id` are present and `user_id != resource_owner_id`.
    pub fn forbid_owner(mut self) -> Self {
        self.forbid_owner_match = true;
        self
    }

    pub fn matches(&self, ctx: &AbacContext) -> bool {
        for (key, max) in &self.max_numeric {
            match ctx.num_attr(key) {
                Some(v) if v <= *max => {}
                _ => return false,
            }
        }
        for (key, allowed) in &self.allowed_values {
            if allowed.is_empty() {
                return false;
            }
            let Some(val) = ctx.str_attr(key) else {
                return false;
            };
            if !allowed.iter().any(|a| a.eq_ignore_ascii_case(val)) {
                return false;
            }
        }
        if self.require_owner_match {
            match (ctx.user_id, ctx.resource_owner_id) {
                (Some(u), Some(owner)) if u == owner => {}
                _ => return false,
            }
        }
        if self.forbid_owner_match {
            match (ctx.user_id, ctx.resource_owner_id) {
                (Some(u), Some(owner)) if u != owner => {}
                _ => return false,
            }
        }
        true
    }
}

impl RbacPolicy {
    pub fn new<I, S>(super_roles: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self {
            super_roles: super_roles
                .into_iter()
                .map(|s| s.into().trim().to_ascii_uppercase())
                .filter(|s| !s.is_empty())
                .collect(),
        }
    }

    pub fn with_super_role(mut self, role_code: impl Into<String>) -> Self {
        let norm = role_code.into().trim().to_ascii_uppercase();
        if !norm.is_empty() && !self.super_roles.contains(&norm) {
            self.super_roles.push(norm);
        }
        self
    }

    pub fn is_super_role(&self, role_code: &str) -> bool {
        let norm = role_code.trim().to_ascii_uppercase();
        self.super_roles.iter().any(|r| r == &norm)
    }

    pub fn allows<S: AsRef<str>>(
        &self,
        role_code: &str,
        granted_permissions: &[S],
        required: &str,
    ) -> bool {
        self.allows_multi(&[role_code], granted_permissions, required)
    }

    pub fn allows_multi<R: AsRef<str>, S: AsRef<str>>(
        &self,
        role_codes: &[R],
        granted_permissions: &[S],
        required: &str,
    ) -> bool {
        let req = required.trim();
        if req.is_empty() {
            return false;
        }
        for p in granted_permissions {
            let raw = p.as_ref().trim();
            if let Some(denied) = raw.strip_prefix('!') {
                if permission_matches(denied, req) {
                    return false;
                }
            }
        }
        if role_codes.iter().any(|r| self.is_super_role(r.as_ref())) {
            return true;
        }
        granted_permissions.iter().any(|p| {
            let g = p.as_ref().trim();
            !g.starts_with('!') && permission_matches(g, req)
        })
    }

    pub fn allows_abac<R: AsRef<str>, S: AsRef<str>>(
        &self,
        role_codes: &[R],
        granted_permissions: &[S],
        required: &str,
        abac_rules: &[AbacRule],
        ctx: &AbacContext,
    ) -> bool {
        let req = required.trim();
        if !self.allows_multi(role_codes, granted_permissions, req) {
            return false;
        }
        if role_codes.iter().any(|r| self.is_super_role(r.as_ref())) {
            return true;
        }
        let matching_rules: Vec<&AbacRule> = abac_rules
            .iter()
            .filter(|rule| permission_matches(&rule.permission, req))
            .collect();
        if matching_rules.is_empty() {
            return true;
        }
        matching_rules.iter().any(|rule| rule.matches(ctx))
    }

    pub fn check_role_assignment(
        &self,
        actor_role: &str,
        target_role: &str,
    ) -> Result<(), &'static str> {
        if !self.is_super_role(actor_role) && self.is_super_role(target_role) {
            return Err("Privilege escalation blocked: only super-admin roles may assign or modify super-admin accounts");
        }
        Ok(())
    }

    pub fn check_permission_grant<A: AsRef<str>, R: AsRef<str>>(
        &self,
        actor_role: &str,
        actor_permissions: &[A],
        target_role: &str,
        requested_permissions: &[R],
    ) -> Result<(), &'static str> {
        if self.is_super_role(actor_role) {
            return Ok(());
        }
        if self.is_super_role(target_role) {
            return Err("Privilege escalation blocked: only super-admin roles may modify super-admin permissions");
        }
        if actor_role.trim().eq_ignore_ascii_case(target_role.trim()) {
            return Err("Privilege escalation blocked: cannot modify permissions of your own role");
        }
        for req in requested_permissions {
            let req_str = req.as_ref().trim();
            if !self.allows(actor_role, actor_permissions, req_str) {
                return Err(
                    "Privilege escalation blocked: cannot grant a permission you do not hold",
                );
            }
            // Prevent stripping an explicit `!deny` restriction via a broader wildcard grant
            // (e.g. actor has `["orders:*", "!orders:delete"]` and tries to grant `"orders:*"`).
            if !req_str.starts_with('!') {
                for ap in actor_permissions {
                    if let Some(denied) = ap.as_ref().trim().strip_prefix('!') {
                        let d = denied.trim();
                        if !d.is_empty()
                            && (permission_matches(req_str, d) || permission_matches(d, req_str))
                        {
                            return Err("Privilege escalation blocked: cannot grant a wildcard covering a denied permission");
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// Export CASL-compatible `{ action, subject }` rules for frontend `useAbility()` consumption.
    /// Super-admin roles receive `{ action: "manage", subject: "all" }`.
    pub fn export_casl_rules<S: AsRef<str>>(
        &self,
        role_code: &str,
        granted_permissions: &[S],
    ) -> Vec<CaslRule> {
        self.export_casl_rules_with(
            role_code,
            granted_permissions,
            &CaslMappingConfig::default(),
        )
    }

    /// Export CASL-compatible `{ action, subject }` rules with custom prefix/action mappings.
    pub fn export_casl_rules_with<S: AsRef<str>>(
        &self,
        role_code: &str,
        granted_permissions: &[S],
        cfg: &CaslMappingConfig,
    ) -> Vec<CaslRule> {
        if self.is_super_role(role_code) {
            let mut rules = vec![CaslRule {
                action: cfg.super_action.clone(),
                subject: cfg.super_subject.clone(),
                inverted: false,
            }];
            for perm in granted_permissions {
                let raw = perm.as_ref().trim();
                if let Some(rest) = raw.strip_prefix('!') {
                    push_casl_rules_for_perm(&mut rules, rest.trim(), true, cfg);
                }
            }
            return rules;
        }
        let mut rules = Vec::new();
        for perm in granted_permissions {
            let raw = perm.as_ref().trim();
            let (inverted, p) = match raw.strip_prefix('!') {
                Some(rest) => (true, rest.trim()),
                None => (false, raw),
            };
            push_casl_rules_for_perm(&mut rules, p, inverted, cfg);
        }
        rules
    }
}

fn push_casl_rules_for_perm(
    rules: &mut Vec<CaslRule>,
    p: &str,
    inverted: bool,
    cfg: &CaslMappingConfig,
) {
    if p == "*" {
        rules.push(CaslRule {
            action: cfg.super_action.clone(),
            subject: cfg.super_subject.clone(),
            inverted,
        });
        return;
    }
    if let Some(subject) = cfg
        .read_prefixes
        .iter()
        .find_map(|pfx| p.strip_prefix(pfx.as_str()))
    {
        if !subject.is_empty() {
            rules.push(CaslRule {
                action: cfg.read_action.clone(),
                subject: if subject == "*" {
                    cfg.super_subject.clone()
                } else {
                    subject.to_string()
                },
                inverted,
            });
        }
    } else if let Some((subject, action)) = p.split_once(':') {
        if !subject.is_empty() && !action.is_empty() {
            let mapped_subject = if subject == "*" {
                cfg.super_subject.clone()
            } else {
                subject.to_string()
            };
            if action == "*" {
                rules.push(CaslRule {
                    action: cfg.super_action.clone(),
                    subject: mapped_subject,
                    inverted,
                });
            } else if action == cfg.write_suffix {
                for act in &cfg.write_actions {
                    rules.push(CaslRule {
                        action: act.clone(),
                        subject: mapped_subject.clone(),
                        inverted,
                    });
                }
            } else {
                rules.push(CaslRule {
                    action: action.to_string(),
                    subject: mapped_subject,
                    inverted,
                });
            }
        }
    }
}

/// Configurable mapping rules for converting permission strings into CASL abilities.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CaslMappingConfig {
    pub read_prefixes: Vec<String>,
    pub read_action: String,
    pub write_suffix: String,
    pub write_actions: Vec<String>,
    pub super_action: String,
    pub super_subject: String,
}

impl Default for CaslMappingConfig {
    fn default() -> Self {
        Self {
            read_prefixes: vec!["menu:".to_string()],
            read_action: "read".to_string(),
            write_suffix: "write".to_string(),
            write_actions: vec![
                "create".to_string(),
                "edit".to_string(),
                "update".to_string(),
                "delete".to_string(),
            ],
            super_action: "manage".to_string(),
            super_subject: "all".to_string(),
        }
    }
}

/// CASL-compatible ability rule exported from Backend RBAC to Frontend `useAbility()`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CaslRule {
    pub action: String,
    pub subject: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub inverted: bool,
}

/// Declarative route-level RBAC rule (single source of truth for HTTP middleware).
#[derive(Debug, Clone)]
pub struct RbacRouteRule {
    pub path_prefix: String,
    pub read_any: Vec<String>,
    pub write_any: Vec<String>,
}

/// Prefix-ordered route permission registry backed by `RbacPolicy`.
#[derive(Debug, Clone, Default)]
pub struct RbacRegistry {
    rules: Vec<RbacRouteRule>,
}

impl RbacRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn route(
        mut self,
        path_prefix: impl Into<String>,
        read_any: &[&str],
        write_any: &[&str],
    ) -> Self {
        self.rules.push(RbacRouteRule {
            path_prefix: path_prefix.into(),
            read_any: read_any.iter().map(|s| (*s).to_string()).collect(),
            write_any: write_any.iter().map(|s| (*s).to_string()).collect(),
        });
        self
    }

    pub fn is_allowed<S: AsRef<str>>(
        &self,
        policy: &RbacPolicy,
        is_read: bool,
        path: &str,
        role_code: &str,
        granted_permissions: &[S],
    ) -> bool {
        let Some(normalized) = normalize_rbac_path_checked(path) else {
            return false;
        };
        let path = normalized.as_str();
        let Some(rule) = self.rules.iter().find(|r| {
            let pfx = r.path_prefix.as_str();
            if pfx == "/" {
                path.starts_with('/')
            } else if pfx.ends_with('/') {
                path.starts_with(pfx)
            } else {
                path == pfx
                    || (path.starts_with(pfx) && path.as_bytes().get(pfx.len()) == Some(&b'/'))
            }
        }) else {
            if policy.is_super_role(role_code) {
                return !granted_permissions
                    .iter()
                    .any(|p| p.as_ref().trim() == "!*");
            }
            return false;
        };
        let required = if is_read {
            &rule.read_any
        } else {
            &rule.write_any
        };
        if required.is_empty() {
            return false;
        }
        required
            .iter()
            .any(|req| policy.allows(role_code, granted_permissions, req))
    }
}

fn decode_percent_once(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hi = (bytes[i + 1] as char).to_digit(16);
            let lo = (bytes[i + 2] as char).to_digit(16);
            if let (Some(h), Some(l)) = (hi, lo) {
                out.push(((h << 4) | l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).ok()
}

fn normalize_rbac_path_checked(raw: &str) -> Option<String> {
    let mut decoded = raw.to_string();
    for _ in 0..3 {
        let next = decode_percent_once(&decoded)?;
        if next == decoded {
            break;
        }
        decoded = next;
    }
    let replaced = decoded.replace('\\', "/");
    let has_trailing_slash = replaced.ends_with('/');
    let mut segments: Vec<&str> = Vec::new();
    for seg in replaced.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                segments.pop();
            }
            other => segments.push(other),
        }
    }
    if segments.is_empty() {
        return Some("/".to_string());
    }
    let mut out = String::from("/");
    out.push_str(&segments.join("/"));
    if has_trailing_slash && !out.ends_with('/') {
        out.push('/');
    }
    Some(out)
}

#[cfg(feature = "database")]
use syathir_orm::{RowExt, SqlExt};

/// `EffectivePermissions` type for rbac.
#[cfg(feature = "database")]
#[derive(Debug, Clone, Default)]
pub struct EffectivePermissions {
    pub roles: Vec<String>,
    pub permissions: Vec<String>,
}

#[cfg(feature = "database")]
mod seeder;
#[cfg(feature = "database")]
mod store;
#[cfg(feature = "database")]
pub use seeder::{RbacSeedReport, RbacSeeder};
#[cfg(feature = "database")]
pub use store::*;

#[cfg(test)]
mod tests;
