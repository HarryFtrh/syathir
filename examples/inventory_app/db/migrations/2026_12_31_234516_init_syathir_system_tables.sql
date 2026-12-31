-- migration: init_syathir_system_tables
-- dialect: postgres
-- Official Syathir system tables (PostgreSQL-first, exact schema match with all framework stores).
-- Recommended for production with DB_AUTO_ENSURE_TABLES=false.

-- migrate:up
-- users table is managed by schema.syathir / create_users_table migration

CREATE TABLE IF NOT EXISTS _syathir_auth_tokens (
    token_hash VARCHAR(64) PRIMARY KEY,
    subject VARCHAR(255) NOT NULL,
    created_at BIGINT NOT NULL,
    expires_at BIGINT
);
CREATE INDEX IF NOT EXISTS idx__syathir_auth_tokens_subject ON _syathir_auth_tokens (subject);
CREATE INDEX IF NOT EXISTS idx__syathir_auth_tokens_expires ON _syathir_auth_tokens (expires_at);

CREATE TABLE IF NOT EXISTS auth_device_sessions (
    session_id VARCHAR(128) PRIMARY KEY,
    user_id BIGINT NOT NULL,
    ip_address TEXT,
    user_agent TEXT,
    scopes_json TEXT NOT NULL DEFAULT '[]',
    created_at_ms BIGINT NOT NULL,
    last_used_at_ms BIGINT NOT NULL,
    expires_at_ms BIGINT,
    revoked_at_ms BIGINT
);
CREATE INDEX IF NOT EXISTS idx_auth_device_sessions_user_exp ON auth_device_sessions (user_id, expires_at_ms);

CREATE TABLE IF NOT EXISTS _syathir_auth_throttles (
    throttle_key VARCHAR(255) PRIMARY KEY,
    attempts INT NOT NULL DEFAULT 0,
    window_started_at_ms BIGINT NOT NULL,
    locked_until_ms BIGINT NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS roles (
    id BIGSERIAL PRIMARY KEY,
    code VARCHAR(64) NOT NULL UNIQUE,
    name VARCHAR(120) NOT NULL,
    description TEXT,
    is_system BOOLEAN NOT NULL DEFAULT FALSE
);

CREATE TABLE IF NOT EXISTS permissions (
    id BIGSERIAL PRIMARY KEY,
    code VARCHAR(120) NOT NULL UNIQUE,
    module VARCHAR(80) NOT NULL DEFAULT 'general',
    description TEXT
);

CREATE TABLE IF NOT EXISTS role_permissions (
    role_id BIGINT NOT NULL REFERENCES roles(id) ON DELETE CASCADE,
    permission_id BIGINT NOT NULL REFERENCES permissions(id) ON DELETE CASCADE,
    PRIMARY KEY (role_id, permission_id)
);
CREATE INDEX IF NOT EXISTS idx_role_permissions_role_id ON role_permissions (role_id);
CREATE INDEX IF NOT EXISTS idx_role_permissions_permission_id ON role_permissions (permission_id);

CREATE TABLE IF NOT EXISTS user_roles (
    user_id BIGINT NOT NULL,
    role_id BIGINT NOT NULL REFERENCES roles(id) ON DELETE CASCADE,
    scope_type VARCHAR(64) NOT NULL DEFAULT '',
    scope_id VARCHAR(128) NOT NULL DEFAULT '',
    PRIMARY KEY (user_id, role_id, scope_type, scope_id)
);
CREATE INDEX IF NOT EXISTS idx_user_roles_role_id ON user_roles (role_id);

CREATE TABLE IF NOT EXISTS user_permissions (
    user_id BIGINT NOT NULL,
    permission_id BIGINT NOT NULL REFERENCES permissions(id) ON DELETE CASCADE,
    is_deny BOOLEAN NOT NULL DEFAULT FALSE,
    scope_type VARCHAR(64) NOT NULL DEFAULT '',
    scope_id VARCHAR(128) NOT NULL DEFAULT '',
    PRIMARY KEY (user_id, permission_id, scope_type, scope_id)
);
CREATE INDEX IF NOT EXISTS idx_user_permissions_permission_id ON user_permissions (permission_id);

CREATE TABLE IF NOT EXISTS _syathir_jobs (
    id VARCHAR(64) PRIMARY KEY,
    queue VARCHAR(64) NOT NULL,
    name VARCHAR(128) NOT NULL,
    payload TEXT NOT NULL,
    attempts BIGINT NOT NULL DEFAULT 0,
    max_attempts BIGINT NOT NULL DEFAULT 3,
    available_at BIGINT NOT NULL,
    reserved_at BIGINT,
    traceparent VARCHAR(128),
    baggage TEXT,
    retry_policy_json TEXT
);
CREATE INDEX IF NOT EXISTS idx__syathir_jobs_queue_avail ON _syathir_jobs (queue, available_at, reserved_at);

CREATE TABLE IF NOT EXISTS _syathir_jobs_failed (
    id VARCHAR(64) PRIMARY KEY,
    queue VARCHAR(64) NOT NULL,
    name VARCHAR(128) NOT NULL,
    payload TEXT NOT NULL,
    attempts BIGINT NOT NULL,
    max_attempts BIGINT NOT NULL,
    error TEXT,
    failed_at BIGINT NOT NULL,
    traceparent VARCHAR(128),
    baggage TEXT,
    retry_policy_json TEXT
);

CREATE TABLE IF NOT EXISTS _syathir_event_outbox (
    id VARCHAR(64) PRIMARY KEY,
    topic VARCHAR(191) NOT NULL,
    payload_json TEXT NOT NULL,
    attempts INTEGER NOT NULL DEFAULT 0,
    max_attempts INTEGER NOT NULL DEFAULT 5,
    available_at_ms BIGINT NOT NULL,
    dispatched_at_ms BIGINT,
    last_error TEXT
);
CREATE INDEX IF NOT EXISTS idx__syathir_event_outbox_pending ON _syathir_event_outbox (dispatched_at_ms, available_at_ms);

CREATE TABLE IF NOT EXISTS cache (
    "key" VARCHAR(255) PRIMARY KEY,
    value TEXT NOT NULL,
    expiration_ms BIGINT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_cache_exp ON cache (expiration_ms);

-- migrate:down
DROP TABLE IF EXISTS cache;
DROP TABLE IF EXISTS _syathir_event_outbox;
DROP TABLE IF EXISTS _syathir_jobs_failed;
DROP TABLE IF EXISTS _syathir_jobs;
DROP TABLE IF EXISTS user_permissions;
DROP TABLE IF EXISTS user_roles;
DROP TABLE IF EXISTS role_permissions;
DROP TABLE IF EXISTS permissions;
DROP TABLE IF EXISTS roles;
DROP TABLE IF EXISTS _syathir_auth_throttles;
DROP TABLE IF EXISTS auth_device_sessions;
DROP TABLE IF EXISTS _syathir_auth_tokens;
-- users table is managed by schema.syathir / create_users_table migration
