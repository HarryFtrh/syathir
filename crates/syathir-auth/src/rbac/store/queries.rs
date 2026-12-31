use super::*;

impl DatabaseRbacStore {
    pub async fn list_roles(&self) -> syathir_core::Result<Vec<(i64, String, String, bool)>> {
        self.tables.validate()?;
        let sql = format!(
            "SELECT id, code, name, is_system FROM {} ORDER BY id ASC",
            self.tables.roles
        );
        let rows = self
            .db
            .query_all(&sql, syathir_orm::params![])
            .await
            .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;
        Ok(rows
            .into_iter()
            .filter_map(|r| {
                let id = r.i64("id")?;
                let code = r.str("code")?;
                let name = r.str("name").unwrap_or_default();
                let is_system = row_bool_flag(&r, "is_system");
                Some((id, code, name, is_system))
            })
            .collect())
    }

    pub async fn list_permissions(&self) -> syathir_core::Result<Vec<(i64, String, String)>> {
        self.tables.validate()?;
        let sql = format!(
            "SELECT id, code, module FROM {} ORDER BY module ASC, id ASC",
            self.tables.permissions
        );
        let rows = self
            .db
            .query_all(&sql, syathir_orm::params![])
            .await
            .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;
        Ok(rows
            .into_iter()
            .filter_map(|r| {
                Some((
                    r.i64("id")?,
                    r.str("code")?,
                    r.str("module").unwrap_or_default(),
                ))
            })
            .collect())
    }

    pub async fn list_permissions_detailed(
        &self,
    ) -> syathir_core::Result<Vec<(i64, String, String, String)>> {
        self.tables.validate()?;
        let sql = format!(
            "SELECT id, code, module, description FROM {} ORDER BY module ASC, code ASC",
            self.tables.permissions
        );
        let rows = self
            .db
            .query_all(&sql, syathir_orm::params![])
            .await
            .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;
        Ok(rows
            .into_iter()
            .filter_map(|r| {
                Some((
                    r.i64("id")?,
                    r.str("code")?,
                    r.str("module").unwrap_or_default(),
                    r.str("description").unwrap_or_default(),
                ))
            })
            .collect())
    }

    pub async fn list_user_roles(
        &self,
    ) -> syathir_core::Result<Vec<(i64, String, String, String)>> {
        self.tables.validate()?;
        let t = &self.tables;
        let sql = format!(
            "SELECT ur.user_id, r.code AS role_code, ur.scope_type, ur.scope_id \
             FROM {} ur JOIN {} r ON r.id = ur.role_id ORDER BY ur.user_id ASC, r.code ASC",
            t.user_roles, t.roles
        );
        let rows = self
            .db
            .query_all(&sql, syathir_orm::params![])
            .await
            .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;
        Ok(rows
            .into_iter()
            .filter_map(|r| {
                Some((
                    r.i64("user_id")?,
                    r.str("role_code")?,
                    r.str("scope_type").unwrap_or_default(),
                    r.str("scope_id").unwrap_or_default(),
                ))
            })
            .collect())
    }

    pub async fn list_user_permissions(
        &self,
    ) -> syathir_core::Result<Vec<(i64, String, bool, String, String)>> {
        self.tables.validate()?;
        let t = &self.tables;
        let sql = format!(
            "SELECT up.user_id, p.code AS perm_code, up.is_deny, up.scope_type, up.scope_id \
             FROM {} up JOIN {} p ON p.id = up.permission_id ORDER BY up.user_id ASC, p.code ASC",
            t.user_permissions, t.permissions
        );
        let rows = self
            .db
            .query_all(&sql, syathir_orm::params![])
            .await
            .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;
        Ok(rows
            .into_iter()
            .filter_map(|r| {
                let deny = row_bool_flag(&r, "is_deny");
                Some((
                    r.i64("user_id")?,
                    r.str("perm_code")?,
                    deny,
                    r.str("scope_type").unwrap_or_default(),
                    r.str("scope_id").unwrap_or_default(),
                ))
            })
            .collect())
    }

    pub async fn role_code_by_id(&self, role_id: i64) -> syathir_core::Result<Option<String>> {
        self.tables.validate()?;
        let sql = format!(
            "SELECT code FROM {} WHERE id = {}",
            self.tables.roles,
            syathir_orm::sql_placeholder(self.db.backend(), 1)
        );
        self.db
            .query_str(&sql, "code", syathir_orm::params![role_id])
            .await
            .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))
    }

    pub async fn role_code_by_user_id(&self, user_id: i64) -> syathir_core::Result<Option<String>> {
        self.tables.validate()?;
        let t = &self.tables;
        let sql = format!(
            "SELECT r.code FROM {} u LEFT JOIN {} r ON r.id = u.{} WHERE u.{} = {}",
            t.users,
            t.roles,
            t.users_role_id_col,
            t.users_id_col,
            syathir_orm::sql_placeholder(self.db.backend(), 1)
        );
        self.db
            .query_str(&sql, "code", syathir_orm::params![user_id])
            .await
            .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))
    }

    pub async fn load_role_permissions(
        &self,
        role_code: &str,
    ) -> syathir_core::Result<Vec<String>> {
        self.tables.validate()?;
        let t = &self.tables;
        let sql = format!(
            "SELECT p.code FROM {} rp \
             JOIN {} r ON r.id = rp.role_id \
             JOIN {} p ON p.id = rp.permission_id \
             WHERE r.code = {} ORDER BY p.id ASC",
            t.role_permissions,
            t.roles,
            t.permissions,
            syathir_orm::sql_placeholder(self.db.backend(), 1)
        );
        let rows = self
            .db
            .query_all(&sql, syathir_orm::params![role_code.to_string()])
            .await
            .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;
        Ok(rows.iter().filter_map(|r| r.str("code")).collect())
    }

    pub async fn get_role_permissions_by_id(
        &self,
        role_id: i64,
    ) -> syathir_core::Result<Vec<String>> {
        self.tables.validate()?;
        let t = &self.tables;
        let sql = format!(
            "SELECT p.code FROM {} rp \
             JOIN {} p ON p.id = rp.permission_id \
             WHERE rp.role_id = {} ORDER BY p.id ASC",
            t.role_permissions,
            t.permissions,
            syathir_orm::sql_placeholder(self.db.backend(), 1)
        );
        let rows = self
            .db
            .query_all(&sql, syathir_orm::params![role_id])
            .await
            .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;
        Ok(rows.iter().filter_map(|r| r.str("code")).collect())
    }

    pub async fn effective_user_permissions(
        &self,
        user_id: i64,
        scope: Option<(&str, &str)>,
    ) -> syathir_core::Result<EffectivePermissions> {
        self.tables.validate()?;
        let t = &self.tables;
        let cache_key = (
            user_id,
            scope.map(|(st, si)| (st.to_string(), si.to_string())),
        );
        let version_stamp = self.current_version_stamp(user_id).await;
        if let Some(stamp) = version_stamp {
            if !self.cache_ttl.is_zero() {
                let guard = self.cache.read().await;
                if let Some(entry) = guard.get(&cache_key) {
                    if std::time::Instant::now() < entry.expires_at && entry.version_stamp == stamp
                    {
                        return Ok(entry.value.clone());
                    }
                }
            }
        }

        let (st, si) = scope.unwrap_or(("", ""));
        let backend = self.db.backend();
        let role_raw = format!(
            "SELECT DISTINCT r.code FROM {} ur \
             JOIN {} r ON r.id = ur.role_id \
             WHERE ur.user_id = ? \
             AND ((ur.scope_type = '' AND ur.scope_id = '') OR (ur.scope_type = ? AND ur.scope_id = ?))",
            t.user_roles, t.roles
        );
        let role_sql = syathir_orm::rewrite_placeholders(backend, &role_raw);
        let role_rows = self
            .db
            .query_all(
                &role_sql,
                syathir_orm::params![user_id, st.to_string(), si.to_string()],
            )
            .await
            .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;
        let mut roles: Vec<String> = role_rows.iter().filter_map(|r| r.str("code")).collect();

        let rp_raw = format!(
            "SELECT DISTINCT p.code FROM {} ur \
             JOIN {} rp ON rp.role_id = ur.role_id \
             JOIN {} p ON p.id = rp.permission_id \
             WHERE ur.user_id = ? \
             AND ((ur.scope_type = '' AND ur.scope_id = '') OR (ur.scope_type = ? AND ur.scope_id = ?))",
            t.user_roles, t.role_permissions, t.permissions
        );
        let rp_sql = syathir_orm::rewrite_placeholders(backend, &rp_raw);
        let rp_rows = self
            .db
            .query_all(
                &rp_sql,
                syathir_orm::params![user_id, st.to_string(), si.to_string()],
            )
            .await
            .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;

        let mut perms: Vec<String> = rp_rows.iter().filter_map(|r| r.str("code")).collect();
        let mut perms_seen: std::collections::HashSet<String> = perms.iter().cloned().collect();

        match self.role_code_by_user_id(user_id).await {
            Ok(Some(primary_code)) => {
                if !primary_code.is_empty() {
                    if !roles.contains(&primary_code) {
                        roles.push(primary_code.clone());
                    }
                    let role_perms = self.load_role_permissions(&primary_code).await?;
                    for p in role_perms {
                        if perms_seen.insert(p.clone()) {
                            perms.push(p);
                        }
                    }
                }
            }
            Ok(None) => {}
            Err(err) => {
                let msg = err.to_string().to_ascii_lowercase();
                let is_optional_schema_absent = msg.contains("no such table")
                    || msg.contains("no such column")
                    || msg.contains("does not exist")
                    || msg.contains("doesn't exist")
                    || msg.contains("unknown column");
                if !is_optional_schema_absent {
                    return Err(err);
                }
            }
        }

        let up_raw = format!(
            "SELECT p.code, up.is_deny FROM {} up \
             JOIN {} p ON p.id = up.permission_id \
             WHERE up.user_id = ? \
             AND ((up.scope_type = '' AND up.scope_id = '') OR (up.scope_type = ? AND up.scope_id = ?))",
            t.user_permissions, t.permissions
        );
        let up_sql = syathir_orm::rewrite_placeholders(backend, &up_raw);
        let up_rows = self
            .db
            .query_all(
                &up_sql,
                syathir_orm::params![user_id, st.to_string(), si.to_string()],
            )
            .await
            .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;

        for row in up_rows {
            if let Some(code) = row.str("code") {
                let deny = row_bool_flag(&row, "is_deny");
                if deny {
                    let clean = code.trim_start_matches('!');
                    let negated = format!("!{clean}");
                    if perms_seen.insert(negated.clone()) {
                        perms.push(negated);
                    }
                } else if perms_seen.insert(code.clone()) {
                    perms.push(code);
                }
            }
        }

        let result = EffectivePermissions {
            roles,
            permissions: perms,
        };
        if let Some(stamp) = version_stamp {
            if !self.cache_ttl.is_zero() {
                let mut cache = self.cache.write().await;
                let current_local = self
                    .local_generation
                    .load(std::sync::atomic::Ordering::Acquire);
                if current_local == stamp.2 {
                    if cache.len() >= self.cache_max_entries {
                        let now = std::time::Instant::now();
                        cache.retain(|_, v| v.expires_at > now);
                        if cache.len() >= self.cache_max_entries {
                            cache.clear();
                        }
                    }
                    let now = std::time::Instant::now();
                    if let Some(expires_at) = now.checked_add(self.cache_ttl) {
                        cache.insert(
                            cache_key,
                            CachedEffective {
                                value: result.clone(),
                                expires_at,
                                version_stamp: stamp,
                            },
                        );
                    }
                }
            }
        }
        Ok(result)
    }

    pub async fn effective_for_scopes(
        &self,
        user_id: i64,
        scopes: &[(&str, &str)],
    ) -> syathir_core::Result<EffectivePermissions> {
        if scopes.is_empty() {
            return self.effective_user_permissions(user_id, None).await;
        }
        if scopes.len() == 1 {
            return self
                .effective_user_permissions(user_id, Some(scopes[0]))
                .await;
        }
        self.tables.validate()?;
        let t = &self.tables;
        let backend = self.db.backend();

        let mut scope_clauses = Vec::with_capacity(scopes.len() + 1);
        scope_clauses.push("(scope_type = '' AND scope_id = '')");
        scope_clauses.extend(std::iter::repeat_n(
            "(scope_type = ? AND scope_id = ?)",
            scopes.len(),
        ));
        let scope_expr = scope_clauses.join(" OR ");
        let scope_expr_ur = scope_expr
            .replace("scope_type", "ur.scope_type")
            .replace("scope_id", "ur.scope_id");
        let scope_expr_up = scope_expr
            .replace("scope_type", "up.scope_type")
            .replace("scope_id", "up.scope_id");

        let build_params = || {
            let mut vals = Vec::with_capacity(1 + scopes.len() * 2);
            vals.push(syathir_orm::Value::from(user_id));
            for &(k, v) in scopes {
                vals.push(syathir_orm::Value::from(k.to_string()));
                vals.push(syathir_orm::Value::from(v.to_string()));
            }
            vals
        };

        let role_raw = format!(
            "SELECT DISTINCT r.code FROM {} ur \
             JOIN {} r ON r.id = ur.role_id \
             WHERE ur.user_id = ? AND ({scope_expr_ur})",
            t.user_roles, t.roles
        );
        let role_sql = syathir_orm::rewrite_placeholders(backend, &role_raw);
        let role_rows = self
            .db
            .query_all(&role_sql, build_params())
            .await
            .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;

        let mut roles_seen = std::collections::HashSet::with_capacity(role_rows.len() + 1);
        let mut roles = Vec::with_capacity(role_rows.len() + 1);
        for row in role_rows {
            if let Some(code) = row.str("code") {
                if roles_seen.insert(code.clone()) {
                    roles.push(code);
                }
            }
        }

        let rp_raw = format!(
            "SELECT DISTINCT p.code FROM {} ur \
             JOIN {} rp ON rp.role_id = ur.role_id \
             JOIN {} p ON p.id = rp.permission_id \
             WHERE ur.user_id = ? AND ({scope_expr_ur})",
            t.user_roles, t.role_permissions, t.permissions
        );
        let rp_sql = syathir_orm::rewrite_placeholders(backend, &rp_raw);
        let rp_rows = self
            .db
            .query_all(&rp_sql, build_params())
            .await
            .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;

        let mut perms_seen = std::collections::HashSet::with_capacity(rp_rows.len() + 8);
        let mut perms = Vec::with_capacity(rp_rows.len() + 8);
        for row in rp_rows {
            if let Some(code) = row.str("code") {
                if perms_seen.insert(code.clone()) {
                    perms.push(code);
                }
            }
        }

        match self.role_code_by_user_id(user_id).await {
            Ok(Some(primary_code)) if !primary_code.is_empty() => {
                if roles_seen.insert(primary_code.clone()) {
                    roles.push(primary_code.clone());
                }
                for p in self.load_role_permissions(&primary_code).await? {
                    if perms_seen.insert(p.clone()) {
                        perms.push(p);
                    }
                }
            }
            Ok(_) => {}
            Err(err) => {
                let msg = err.to_string().to_ascii_lowercase();
                let is_optional_schema_absent = msg.contains("no such table")
                    || msg.contains("no such column")
                    || msg.contains("does not exist")
                    || msg.contains("doesn't exist")
                    || msg.contains("unknown column");
                if !is_optional_schema_absent {
                    return Err(err);
                }
            }
        }

        let up_raw = format!(
            "SELECT p.code, up.is_deny FROM {} up \
             JOIN {} p ON p.id = up.permission_id \
             WHERE up.user_id = ? AND ({scope_expr_up})",
            t.user_permissions, t.permissions
        );
        let up_sql = syathir_orm::rewrite_placeholders(backend, &up_raw);
        let up_rows = self
            .db
            .query_all(&up_sql, build_params())
            .await
            .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;

        for row in up_rows {
            if let Some(code) = row.str("code") {
                let deny = row_bool_flag(&row, "is_deny");
                if deny {
                    let clean = code.trim_start_matches('!');
                    let negated = format!("!{clean}");
                    if perms_seen.insert(negated.clone()) {
                        perms.push(negated);
                    }
                } else if perms_seen.insert(code.clone()) {
                    perms.push(code);
                }
            }
        }

        Ok(EffectivePermissions {
            roles,
            permissions: perms,
        })
    }
}
