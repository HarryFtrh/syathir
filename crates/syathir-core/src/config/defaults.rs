pub const DEFAULT_PROBLEM_BASE_URI: &str = "https://syathir.dev/problems";

pub const DEFAULT_SQL_TRACE_MAX_ENTRIES: usize = 100;
pub const MIN_SQL_TRACE_MAX_ENTRIES: usize = 10;
pub const MAX_SQL_TRACE_MAX_ENTRIES: usize = 5000;

pub const DEFAULT_HOST: &str = "127.0.0.1";
pub const DEFAULT_PORT: u16 = 8000;
pub const DEFAULT_APP_NAME: &str = "Syathir";
pub const DEFAULT_LOG_LEVEL: &str = "info,syathir=debug";

pub const DEFAULT_TOKEN_TTL_SECS: u64 = 30 * 86_400;
pub const DEFAULT_SESSION_TTL_SECS: u64 = 86_400;
pub const DEFAULT_REMEMBER_ME_MAX_AGE_SECS: u64 = DEFAULT_TOKEN_TTL_SECS;
pub const DEFAULT_PASSWORD_RESET_TOKEN_TTL_SECS: u64 = 3_600;
pub const DEFAULT_SESSION_COOKIE_NAME: &str = "_syathir_session";
pub const DEFAULT_AUTH_COOKIE_PATH: &str = "/";
pub const DEFAULT_AUTH_COOKIE_SAME_SITE: &str = "Lax";
pub const DEFAULT_AUTH_MIN_PASSWORD_LENGTH: usize = 8;
pub const DEFAULT_AUTH_MOUNT_PREFIX: &str = "/auth";
pub const DEFAULT_AUTH_INTROSPECT_SCOPE: &str = "read write";
pub const DEFAULT_INTROSPECT_ROLES: &[&str] = &["admin", "super_admin", "service", "introspect"];
pub const DEFAULT_INTROSPECT_PERMISSIONS: &[&str] = &["auth.introspect", "*"];
pub const DEFAULT_AUTH_THROTTLE_MAX_ATTEMPTS: u32 = 5;
pub const DEFAULT_AUTH_THROTTLE_WINDOW_SECS: u64 = 60;
pub const DEFAULT_AUTH_THROTTLE_LOCKOUT_SECS: u64 = 900;

pub const DEFAULT_DB_MAX_CONNECTIONS: u32 = 10;
pub const DEFAULT_DB_MIN_CONNECTIONS: u32 = 1;
pub const DEFAULT_DB_CONNECT_TIMEOUT_SECS: u64 = 8;
pub const DEFAULT_DB_IDLE_TIMEOUT_SECS: u64 = 300;
pub const DEFAULT_DB_MAX_LIFETIME_SECS: u64 = 1800;
pub const DEFAULT_SQLITE_BUSY_TIMEOUT_SECS: u64 = 5;
pub const DEFAULT_SQLITE_JOURNAL_MODE: &str = "wal";
pub const DEFAULT_SQLITE_FILENAME: &str = "syathir.sqlite";
pub const DEFAULT_DATABASE_DIR: &str = "database";

pub const DEFAULT_QUEUE_DRIVER: &str = "memory";
pub const DEFAULT_QUEUE_NAME: &str = "default";
pub const DEFAULT_QUEUE_PREFIX: &str = "syathir_queue";
pub const DEFAULT_QUEUE_TABLE_NAME: &str = "_syathir_jobs";
pub const DEFAULT_QUEUE_MAX_RETRIES: u32 = 3;
pub const DEFAULT_QUEUE_BACKOFF_MS: u64 = 100;

pub const DEFAULT_MAIL_DRIVER: &str = "log";
pub const DEFAULT_MAIL_FROM_ADDRESS: &str = "no-reply@example.localhost";

pub const DEFAULT_BODY_LIMIT_BYTES: usize = 10 * 1024 * 1024;
pub const DEFAULT_HSTS_MAX_AGE_SECS: u64 = 31_536_000;
pub const DEFAULT_PERMISSIONS_POLICY: &str = "geolocation=(), camera=(), microphone=()";
pub const DEFAULT_COOP: &str = "same-origin";
pub const DEFAULT_CORP: &str = "same-origin";
pub const DEFAULT_ALT_SVC: &str = "h3=\":443\"; ma=86400";
pub const DEFAULT_REFERRER_POLICY: &str = "strict-origin-when-cross-origin";
pub const DEFAULT_FRAME_OPTIONS: &str = "SAMEORIGIN";
pub const DEFAULT_IDEMPOTENCY_TTL_SECS: u64 = 86_400;

pub const DEFAULT_RATE_LIMIT_MAX: u32 = 60;
pub const DEFAULT_RATE_LIMIT_WINDOW_SECS: u64 = 60;
pub const DEFAULT_RATE_LIMIT_KEY_BY: &str = "identity";
pub const DEFAULT_RATE_LIMIT_FALLBACK_KEY: &str = "unknown_client";

pub const DEFAULT_CSRF_COOKIE_NAME: &str = "_syathir_csrf";
pub const DEFAULT_CSRF_HEADER_NAME: &str = "csrf-token";
pub const DEFAULT_CSRF_COOKIE_PATH: &str = "/";
pub const DEFAULT_CORS_ALLOWED_METHODS: &str = "GET,POST,PUT,PATCH,DELETE,HEAD,OPTIONS";

pub const DEFAULT_STORAGE_DISK: &str = "local";
pub const DEFAULT_STORAGE_ROOT: &str = "storage/app";
pub const DEFAULT_STORAGE_DIR: &str = "storage";

pub const DEFAULT_REQUEST_ID_HEADER: &str = "request-id";
pub const DEFAULT_CACHE_DRIVER: &str = "memory";
pub const DEFAULT_CACHE_PREFIX: &str = "syathir_cache";
pub const DEFAULT_CACHE_TTL_SECS: u64 = 3_600;

pub const DEFAULT_SIGNED_URL_EXPIRES_PARAM: &str = "expires";
pub const DEFAULT_SIGNED_URL_SIGNATURE_PARAM: &str = "signature";

pub const DEFAULT_LOCALE: &str = "en";
pub const DEFAULT_FALLBACK_LOCALE: &str = "en";
pub const DEFAULT_INERTIA_VERSION: &str = "1.0.0";
pub const DEFAULT_NOTIFICATIONS_TABLE_NAME: &str = "_syathir_notifications";

pub const DEFAULT_SEARCH_DRIVER: &str = "memory";
pub const DEFAULT_MEILISEARCH_HOST: &str = "http://localhost:7700";
pub const DEFAULT_ELASTICSEARCH_URL: &str = "http://localhost:9200";
pub const DEFAULT_OPENSEARCH_URL: &str = "http://localhost:9200";
