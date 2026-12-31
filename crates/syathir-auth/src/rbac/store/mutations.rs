use super::*;

impl DatabaseRbacStore {
    pub async fn upsert_role(
        &self,
        code: &str,
        name: &str,
        description: Option<&str>,
        is_system: bool,
    ) -> syathir_core::Result<i64> {
        self.tables.validate()?;
        let backend = self.db.backend();
        let roles_tbl = &self.tables.roles;
        let desc = description.unwrap_or("").to_string();
        let raw_sql = match backend {
            syathir_orm::Backend::MySql => format!(
                "INSERT INTO {roles_tbl} (code, name, description, is_system) VALUES (?, ?, ?, ?) \
                 ON DUPLICATE KEY UPDATE name = VALUES(name), description = VALUES(description), is_system = VALUES(is_system)"
            ),
            _ => format!(
                "INSERT INTO {roles_tbl} (code, name, description, is_system) VALUES (?, ?, ?, ?) \
                 ON CONFLICT (code) DO UPDATE SET name = EXCLUDED.name, description = EXCLUDED.description, is_system = EXCLUDED.is_system"
            ),
        };
        let sql = syathir_orm::rewrite_placeholders(backend, &raw_sql);
        self.db
            .exec(
                &sql,
                syathir_orm::params![code.to_string(), name.to_string(), desc, is_system],
            )
            .await
            .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;
        let sel_raw = format!("SELECT id FROM {roles_tbl} WHERE code = ?");
        let sel_sql = syathir_orm::rewrite_placeholders(backend, &sel_raw);
        let row = self
            .db
            .query_one(&sel_sql, syathir_orm::params![code.to_string()])
            .await
            .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?
            .ok_or_else(|| {
                syathir_core::SyathirError::Database("Upserted role not found".into())
            })?;
        self.invalidate_all().await;
        Ok(row.i64_or("id", 0))
    }

    /// Batch upsert roles in chunked multi-row statements and return `code -> id` map.
    pub async fn upsert_roles_batch(
        &self,
        roles: &[(&str, &str, Option<&str>, bool)],
    ) -> syathir_core::Result<std::collections::HashMap<String, i64>> {
        self.tables.validate()?;
        if roles.is_empty() {
            return Ok(std::collections::HashMap::new());
        }
        let backend = self.db.backend();
        let roles_tbl = &self.tables.roles;
        for chunk in roles.chunks(100) {
            let tuples = vec!["(?, ?, ?, ?)"; chunk.len()].join(", ");
            let raw_sql = match backend {
                syathir_orm::Backend::MySql => format!(
                    "INSERT INTO {roles_tbl} (code, name, description, is_system) VALUES {tuples} \
                     ON DUPLICATE KEY UPDATE name = VALUES(name), description = VALUES(description), is_system = VALUES(is_system)"
                ),
                _ => format!(
                    "INSERT INTO {roles_tbl} (code, name, description, is_system) VALUES {tuples} \
                     ON CONFLICT (code) DO UPDATE SET name = EXCLUDED.name, description = EXCLUDED.description, is_system = EXCLUDED.is_system"
                ),
            };
            let sql = syathir_orm::rewrite_placeholders(backend, &raw_sql);
            let mut vals = Vec::with_capacity(chunk.len() * 4);
            for (code, name, desc, is_system) in chunk {
                vals.push(syathir_orm::Value::from((*code).to_string()));
                vals.push(syathir_orm::Value::from((*name).to_string()));
                vals.push(syathir_orm::Value::from(desc.unwrap_or("").to_string()));
                vals.push(syathir_orm::Value::from(*is_system));
            }
            self.db
                .exec(&sql, vals)
                .await
                .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;
        }
        let mut out = std::collections::HashMap::with_capacity(roles.len());
        for chunk in roles.chunks(200) {
            let in_ph = vec!["?"; chunk.len()].join(", ");
            let sel_raw = format!("SELECT id, code FROM {roles_tbl} WHERE code IN ({in_ph})");
            let sel_sql = syathir_orm::rewrite_placeholders(backend, &sel_raw);
            let vals: Vec<syathir_orm::Value> = chunk
                .iter()
                .map(|(code, _, _, _)| syathir_orm::Value::from((*code).to_string()))
                .collect();
            let rows = self
                .db
                .query_all(&sel_sql, vals)
                .await
                .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;
            for row in rows {
                if let Some(code) = row.str("code") {
                    out.insert(code, row.i64_or("id", 0));
                }
            }
        }
        self.invalidate_all().await;
        Ok(out)
    }

    /// Batch upsert permissions in chunked multi-row statements.
    pub async fn upsert_permissions_batch(
        &self,
        perms: &[(&str, &str, Option<&str>)],
    ) -> syathir_core::Result<()> {
        self.tables.validate()?;
        if perms.is_empty() {
            return Ok(());
        }
        let backend = self.db.backend();
        let perms_tbl = &self.tables.permissions;
        for chunk in perms.chunks(200) {
            let tuples = vec!["(?, ?, ?)"; chunk.len()].join(", ");
            let raw_sql = match backend {
                syathir_orm::Backend::MySql => format!(
                    "INSERT INTO {perms_tbl} (code, module, description) VALUES {tuples} \
                     ON DUPLICATE KEY UPDATE module = VALUES(module), description = VALUES(description)"
                ),
                _ => format!(
                    "INSERT INTO {perms_tbl} (code, module, description) VALUES {tuples} \
                     ON CONFLICT (code) DO UPDATE SET module = EXCLUDED.module, description = EXCLUDED.description"
                ),
            };
            let sql = syathir_orm::rewrite_placeholders(backend, &raw_sql);
            let mut vals = Vec::with_capacity(chunk.len() * 3);
            for (code, module, desc) in chunk {
                vals.push(syathir_orm::Value::from((*code).to_string()));
                vals.push(syathir_orm::Value::from((*module).to_string()));
                vals.push(syathir_orm::Value::from(desc.unwrap_or("").to_string()));
            }
            self.db
                .exec(&sql, vals)
                .await
                .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;
        }
        self.invalidate_all().await;
        Ok(())
    }

    pub async fn delete_role(&self, code: &str) -> syathir_core::Result<u64> {
        self.tables.validate()?;
        let t = &self.tables;
        let p1 = syathir_orm::sql_placeholder(self.db.backend(), 1);
        let tx = self
            .db
            .begin()
            .await
            .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;
        let sel_sql = format!("SELECT id, is_system FROM {} WHERE code = {p1}", t.roles);
        let row = tx
            .query_one(&sel_sql, syathir_orm::params![code.to_string()])
            .await
            .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;
        let Some(row) = row else {
            return Ok(0);
        };
        if row_bool_flag(&row, "is_system") {
            return Err(syathir_core::SyathirError::Forbidden);
        }
        let role_id = row.i64_or("id", 0);
        let del_rp = format!("DELETE FROM {} WHERE role_id = {p1}", t.role_permissions);
        tx.exec(&del_rp, syathir_orm::params![role_id])
            .await
            .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;
        let del_ur = format!("DELETE FROM {} WHERE role_id = {p1}", t.user_roles);
        tx.exec(&del_ur, syathir_orm::params![role_id])
            .await
            .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;
        let del_r = format!(
            "DELETE FROM {} WHERE id = {p1} AND is_system = FALSE",
            t.roles
        );
        let affected = tx
            .exec(&del_r, syathir_orm::params![role_id])
            .await
            .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;
        if affected == 0 {
            return Err(syathir_core::SyathirError::Forbidden);
        }
        tx.commit()
            .await
            .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;
        self.invalidate_all().await;
        Ok(affected)
    }

    pub async fn upsert_permission(
        &self,
        code: &str,
        module: &str,
        description: Option<&str>,
    ) -> syathir_core::Result<()> {
        self.tables.validate()?;
        let t = &self.tables;
        let backend = self.db.backend();
        let raw_sql = match backend {
            syathir_orm::Backend::MySql => format!(
                "INSERT INTO {} (code, module, description) VALUES (?, ?, ?) \
                 ON DUPLICATE KEY UPDATE module = VALUES(module), description = VALUES(description)",
                t.permissions
            ),
            _ => format!(
                "INSERT INTO {} (code, module, description) VALUES (?, ?, ?) \
                 ON CONFLICT (code) DO UPDATE SET module = EXCLUDED.module, description = EXCLUDED.description",
                t.permissions
            ),
        };
        let sql = syathir_orm::rewrite_placeholders(backend, &raw_sql);
        self.db
            .exec(
                &sql,
                syathir_orm::params![
                    code.to_string(),
                    module.to_string(),
                    description.unwrap_or("").to_string()
                ],
            )
            .await
            .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;
        self.invalidate_all().await;
        Ok(())
    }

    pub async fn set_role_permissions(
        &self,
        role_id: i64,
        codes: &[String],
    ) -> syathir_core::Result<()> {
        self.tables.validate()?;
        let t = &self.tables;
        let backend = self.db.backend();
        let tx = self
            .db
            .begin()
            .await
            .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;
        let del_raw = format!("DELETE FROM {} WHERE role_id = ?", t.role_permissions);
        let del_sql = syathir_orm::rewrite_placeholders(backend, &del_raw);
        tx.exec(&del_sql, syathir_orm::params![role_id])
            .await
            .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;

        for chunk in codes.chunks(200) {
            let mut perm_vals = Vec::with_capacity(chunk.len() * 2);
            let mut perm_tuples = Vec::with_capacity(chunk.len());
            for code in chunk {
                let module = code
                    .trim_start_matches('!')
                    .split([':', '.'])
                    .next()
                    .unwrap_or("general")
                    .to_string();
                perm_tuples.push("(?, ?, '')");
                perm_vals.push(syathir_orm::Value::from(code.clone()));
                perm_vals.push(syathir_orm::Value::from(module));
            }
            let upsert_raw = match backend {
                syathir_orm::Backend::MySql => format!(
                    "INSERT IGNORE INTO {} (code, module, description) VALUES {}",
                    t.permissions,
                    perm_tuples.join(", ")
                ),
                _ => format!(
                    "INSERT INTO {} (code, module, description) VALUES {} ON CONFLICT (code) DO NOTHING",
                    t.permissions,
                    perm_tuples.join(", ")
                ),
            };
            let upsert_sql = syathir_orm::rewrite_placeholders(backend, &upsert_raw);
            tx.exec(&upsert_sql, perm_vals)
                .await
                .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;

            let in_placeholders = vec!["?"; chunk.len()].join(", ");
            let ins_raw = match backend {
                syathir_orm::Backend::MySql => format!(
                    "INSERT IGNORE INTO {} (role_id, permission_id) \
                     SELECT ?, id FROM {} WHERE code IN ({in_placeholders})",
                    t.role_permissions, t.permissions
                ),
                _ => format!(
                    "INSERT INTO {} (role_id, permission_id) \
                     SELECT ?, id FROM {} WHERE code IN ({in_placeholders}) ON CONFLICT DO NOTHING",
                    t.role_permissions, t.permissions
                ),
            };
            let ins_sql = syathir_orm::rewrite_placeholders(backend, &ins_raw);
            let mut ins_vals = Vec::with_capacity(chunk.len() + 1);
            ins_vals.push(syathir_orm::Value::from(role_id));
            for code in chunk {
                ins_vals.push(syathir_orm::Value::from(code.clone()));
            }
            tx.exec(&ins_sql, ins_vals)
                .await
                .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;
        }
        tx.commit()
            .await
            .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;
        self.invalidate_all().await;
        Ok(())
    }

    pub async fn delete_role_permissions(&self, role_id: i64) -> syathir_core::Result<()> {
        self.tables.validate()?;
        let sql = format!(
            "DELETE FROM {} WHERE role_id = {}",
            self.tables.role_permissions,
            syathir_orm::sql_placeholder(self.db.backend(), 1)
        );
        self.db
            .exec(&sql, syathir_orm::params![role_id])
            .await
            .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;
        self.invalidate_all().await;
        Ok(())
    }

    pub async fn assign_role(&self, user_id: i64, role_code: &str) -> syathir_core::Result<()> {
        self.assign_scoped_role(user_id, role_code, "", "").await
    }

    pub async fn assign_scoped_role(
        &self,
        user_id: i64,
        role_code: &str,
        scope_type: &str,
        scope_id: &str,
    ) -> syathir_core::Result<()> {
        self.tables.validate()?;
        let t = &self.tables;
        let backend = self.db.backend();
        let raw_sql = match backend {
            syathir_orm::Backend::MySql => format!(
                "INSERT IGNORE INTO {} (user_id, role_id, scope_type, scope_id) \
                 SELECT ?, id, ?, ? FROM {} WHERE code = ?",
                t.user_roles, t.roles
            ),
            _ => format!(
                "INSERT INTO {} (user_id, role_id, scope_type, scope_id) \
                 SELECT ?, id, ?, ? FROM {} WHERE code = ? ON CONFLICT DO NOTHING",
                t.user_roles, t.roles
            ),
        };
        let sql = syathir_orm::rewrite_placeholders(backend, &raw_sql);
        self.db
            .exec(
                &sql,
                syathir_orm::params![
                    user_id,
                    scope_type.to_string(),
                    scope_id.to_string(),
                    role_code.to_string()
                ],
            )
            .await
            .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;
        self.invalidate_user(user_id).await;
        Ok(())
    }

    pub async fn revoke_role(
        &self,
        user_id: i64,
        role_code: &str,
        scope_type: &str,
        scope_id: &str,
    ) -> syathir_core::Result<()> {
        self.tables.validate()?;
        let t = &self.tables;
        let raw = format!(
            "DELETE FROM {} WHERE user_id = ? AND scope_type = ? AND scope_id = ? \
             AND role_id IN (SELECT id FROM {} WHERE code = ?)",
            t.user_roles, t.roles
        );
        let sql = syathir_orm::rewrite_placeholders(self.db.backend(), &raw);
        self.db
            .exec(
                &sql,
                syathir_orm::params![
                    user_id,
                    scope_type.to_string(),
                    scope_id.to_string(),
                    role_code.to_string()
                ],
            )
            .await
            .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;
        self.invalidate_user(user_id).await;
        Ok(())
    }

    pub async fn give_permission_to_user(
        &self,
        user_id: i64,
        perm_code: &str,
        scope_type: &str,
        scope_id: &str,
    ) -> syathir_core::Result<()> {
        self.upsert_user_permission(user_id, perm_code, false, scope_type, scope_id)
            .await
    }

    pub async fn deny_permission_for_user(
        &self,
        user_id: i64,
        perm_code: &str,
        scope_type: &str,
        scope_id: &str,
    ) -> syathir_core::Result<()> {
        self.upsert_user_permission(user_id, perm_code, true, scope_type, scope_id)
            .await
    }

    async fn upsert_user_permission(
        &self,
        user_id: i64,
        perm_code: &str,
        is_deny: bool,
        scope_type: &str,
        scope_id: &str,
    ) -> syathir_core::Result<()> {
        self.tables.validate()?;
        let t = &self.tables;
        let backend = self.db.backend();
        let raw_sql = match backend {
            syathir_orm::Backend::MySql => format!(
                "INSERT INTO {} (user_id, permission_id, is_deny, scope_type, scope_id) \
                 SELECT ?, id, ?, ?, ? FROM {} WHERE code = ? \
                 ON DUPLICATE KEY UPDATE is_deny = VALUES(is_deny)",
                t.user_permissions, t.permissions
            ),
            _ => format!(
                "INSERT INTO {} (user_id, permission_id, is_deny, scope_type, scope_id) \
                 SELECT ?, id, ?, ?, ? FROM {} WHERE code = ? \
                 ON CONFLICT (user_id, permission_id, scope_type, scope_id) DO UPDATE SET is_deny = EXCLUDED.is_deny",
                t.user_permissions, t.permissions
            ),
        };
        let sql = syathir_orm::rewrite_placeholders(backend, &raw_sql);
        self.db
            .exec(
                &sql,
                syathir_orm::params![
                    user_id,
                    is_deny,
                    scope_type.to_string(),
                    scope_id.to_string(),
                    perm_code.to_string()
                ],
            )
            .await
            .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;
        self.invalidate_user(user_id).await;
        Ok(())
    }

    pub async fn revoke_user_permission(
        &self,
        user_id: i64,
        perm_code: &str,
        scope_type: &str,
        scope_id: &str,
    ) -> syathir_core::Result<()> {
        self.tables.validate()?;
        let t = &self.tables;
        let raw = format!(
            "DELETE FROM {} WHERE user_id = ? AND scope_type = ? AND scope_id = ? \
             AND permission_id IN (SELECT id FROM {} WHERE code = ?)",
            t.user_permissions, t.permissions
        );
        let sql = syathir_orm::rewrite_placeholders(self.db.backend(), &raw);
        self.db
            .exec(
                &sql,
                syathir_orm::params![
                    user_id,
                    scope_type.to_string(),
                    scope_id.to_string(),
                    perm_code.to_string()
                ],
            )
            .await
            .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;
        self.invalidate_user(user_id).await;
        Ok(())
    }

    pub async fn seed_permissions(&self, defs: &[(&str, &str, &str)]) -> syathir_core::Result<()> {
        self.tables.validate()?;
        let perms_tbl = &self.tables.permissions;
        let backend = self.db.backend();
        for chunk in defs.chunks(200) {
            let tuples = vec!["(?, ?, ?)"; chunk.len()].join(", ");
            let raw_sql = match backend {
                syathir_orm::Backend::MySql => format!(
                    "INSERT IGNORE INTO {perms_tbl} (code, module, description) VALUES {tuples}"
                ),
                _ => format!(
                    "INSERT INTO {perms_tbl} (code, module, description) VALUES {tuples} ON CONFLICT (code) DO NOTHING"
                ),
            };
            let sql = syathir_orm::rewrite_placeholders(backend, &raw_sql);
            let mut vals = Vec::with_capacity(chunk.len() * 3);
            for (code, module, description) in chunk {
                vals.push(syathir_orm::Value::from((*code).to_string()));
                vals.push(syathir_orm::Value::from((*module).to_string()));
                vals.push(syathir_orm::Value::from((*description).to_string()));
            }
            self.db
                .exec(&sql, vals)
                .await
                .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;
        }
        self.invalidate_all().await;
        Ok(())
    }
}
