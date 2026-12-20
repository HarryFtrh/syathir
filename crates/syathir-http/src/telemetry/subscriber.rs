use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use chrono::Utc;
use tracing_subscriber::fmt::MakeWriter;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::EnvFilter;

use crate::telemetry::otlp::{OtlpConfig, OtlpLayer};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogFormat {

    Pretty,

    Json,

    Compact,
}

#[derive(Debug, Clone)]
pub struct TelemetryConfig {

    pub format: LogFormat,

    pub default_filter: String,

    pub otlp: Option<OtlpConfig>,

    /// Optional file path to mirror logs alongside stdout (from `LOG_FILE`).
    /// Can point anywhere (e.g. `/var/log/myapp/app.log` or `storage/logs/app.log`).
    pub log_file: Option<PathBuf>,

    /// When `true` (default, `LOG_ROTATE=daily`), rotates file logs daily as `<stem>-YYYY-MM-DD.<ext>`.
    /// Set `LOG_ROTATE=none` to append to the exact `LOG_FILE` path without date suffix.
    pub log_rotate_daily: bool,
}

fn env_log_file() -> Option<PathBuf> {
    std::env::var("LOG_FILE")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
}

fn env_log_rotate_daily() -> bool {
    match std::env::var("LOG_ROTATE") {
        Ok(v) => !matches!(
            v.trim().to_ascii_lowercase().as_str(),
            "none" | "false" | "0" | "off"
        ),
        Err(_) => true,
    }
}

impl Default for TelemetryConfig {
    fn default() -> Self {
        Self {
            format: LogFormat::Pretty,
            default_filter: "info".to_string(),
            otlp: OtlpConfig::from_env(),
            log_file: env_log_file(),
            log_rotate_daily: env_log_rotate_daily(),
        }
    }
}

impl TelemetryConfig {

    pub fn production() -> Self {
        Self {
            format: LogFormat::Json,
            default_filter: "info".to_string(),
            otlp: OtlpConfig::from_env(),
            log_file: env_log_file(),
            log_rotate_daily: env_log_rotate_daily(),
        }
    }

    pub fn development() -> Self {
        Self {
            format: LogFormat::Pretty,
            default_filter: "debug".to_string(),
            otlp: OtlpConfig::from_env(),
            log_file: env_log_file(),
            log_rotate_daily: env_log_rotate_daily(),
        }
    }

    pub fn from_env() -> Self {
        let is_prod = syathir_core::is_production_like();
        let format_str = syathir_core::env_or("LOG_FORMAT", if is_prod { "json" } else { "pretty" });
        let format = match format_str.trim().to_ascii_lowercase().as_str() {
            "json" => LogFormat::Json,
            "compact" => LogFormat::Compact,
            _ => LogFormat::Pretty,
        };
        let default_filter = syathir_core::env_or("LOG_LEVEL", syathir_core::DEFAULT_LOG_LEVEL);
        Self {
            format,
            default_filter,
            otlp: OtlpConfig::from_env(),
            log_file: env_log_file(),
            log_rotate_daily: env_log_rotate_daily(),
        }
    }

    pub fn from_app_config(cfg: &syathir_core::AppConfig) -> Self {
        let format_str = syathir_core::env_or(
            "LOG_FORMAT",
            if cfg.server.env.is_production() { "json" } else { "pretty" },
        );
        let format = match format_str.trim().to_ascii_lowercase().as_str() {
            "json" => LogFormat::Json,
            "compact" => LogFormat::Compact,
            _ => LogFormat::Pretty,
        };
        Self {
            format,
            default_filter: cfg.server.log_level.clone(),
            otlp: OtlpConfig::from_env(),
            log_file: env_log_file(),
            log_rotate_daily: env_log_rotate_daily(),
        }
    }

    pub fn with_otlp(mut self, otlp: OtlpConfig) -> Self {
        self.otlp = Some(otlp);
        self
    }

    pub fn with_log_file(mut self, path: impl Into<PathBuf>) -> Self {
        self.log_file = Some(path.into());
        self
    }

    pub fn with_log_rotate_daily(mut self, daily: bool) -> Self {
        self.log_rotate_daily = daily;
        self
    }
}

struct DailyFileState {
    date_tag: String,
    file: Option<File>,
}

#[derive(Clone)]
struct DailyFileMakeWriter {
    base_path: PathBuf,
    rotate_daily: bool,
    state: Arc<Mutex<DailyFileState>>,
}

impl DailyFileMakeWriter {
    fn new(base_path: PathBuf, rotate_daily: bool) -> Self {
        Self {
            base_path,
            rotate_daily,
            state: Arc::new(Mutex::new(DailyFileState {
                date_tag: String::new(),
                file: None,
            })),
        }
    }

    fn resolve_path(base: &Path, rotate_daily: bool, date_tag: &str) -> PathBuf {
        if !rotate_daily {
            return base.to_path_buf();
        }
        let parent = base.parent().unwrap_or_else(|| Path::new("."));
        let stem = base
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("syathir");
        match base.extension().and_then(|e| e.to_str()) {
            Some(ext) if !ext.is_empty() => parent.join(format!("{stem}-{date_tag}.{ext}")),
            _ => parent.join(format!("{stem}-{date_tag}.log")),
        }
    }

    fn write_bytes(&self, buf: &[u8]) -> io::Result<usize> {
        let today = if self.rotate_daily {
            Utc::now().format("%Y-%m-%d").to_string()
        } else {
            String::new()
        };
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if guard.file.is_none() || (self.rotate_daily && guard.date_tag != today) {
            let target = Self::resolve_path(&self.base_path, self.rotate_daily, &today);
            if let Some(parent) = target.parent() {
                if !parent.as_os_str().is_empty() {
                    let _ = fs::create_dir_all(parent);
                }
            }
            let mut opts = OpenOptions::new();
            opts.create(true).append(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                opts.mode(0o600);
            }
            guard.file = opts.open(&target).ok();
            guard.date_tag = today;
        }
        if let Some(ref mut f) = guard.file {
            f.write(buf)
        } else {
            Ok(buf.len())
        }
    }

    fn flush_file(&self) -> io::Result<()> {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(ref mut f) = guard.file {
            f.flush()?;
        }
        Ok(())
    }
}

struct DailyFileWriter {
    inner: DailyFileMakeWriter,
}

impl Write for DailyFileWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.inner.write_bytes(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush_file()
    }
}

impl<'a> MakeWriter<'a> for DailyFileMakeWriter {
    type Writer = DailyFileWriter;

    fn make_writer(&'a self) -> Self::Writer {
        DailyFileWriter {
            inner: self.clone(),
        }
    }
}

pub fn init_subscriber(config: TelemetryConfig) -> bool {
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new(&config.default_filter));

    #[cfg(feature = "otlp")]
    let otlp_layer = config.otlp.and_then(|otlp_cfg| {
        if tokio::runtime::Handle::try_current().is_ok() {
            let (layer, _handle) = OtlpLayer::spawn_exporter(otlp_cfg);
            Some(layer)
        } else {
            None
        }
    });
    #[cfg(not(feature = "otlp"))]
    let otlp_layer: Option<OtlpLayer> = {
        if config.otlp.is_some() {
            tracing::debug!("OTLP config detected, but `otlp` Cargo feature is not enabled; skipping HTTP exporter");
        }
        None
    };

    let file_writer = config
        .log_file
        .map(|p| DailyFileMakeWriter::new(p, config.log_rotate_daily));

    match config.format {
        LogFormat::Json => {
            let stdout_layer = tracing_subscriber::fmt::layer().json().flatten_event(true);
            let file_layer = file_writer.map(|w| {
                tracing_subscriber::fmt::layer()
                    .json()
                    .flatten_event(true)
                    .with_ansi(false)
                    .with_writer(w)
            });
            tracing_subscriber::registry()
                .with(filter)
                .with(otlp_layer)
                .with(stdout_layer)
                .with(file_layer)
                .try_init()
                .is_ok()
        }
        LogFormat::Compact => {
            let stdout_layer = tracing_subscriber::fmt::layer().compact();
            let file_layer = file_writer.map(|w| {
                tracing_subscriber::fmt::layer()
                    .compact()
                    .with_ansi(false)
                    .with_writer(w)
            });
            tracing_subscriber::registry()
                .with(filter)
                .with(otlp_layer)
                .with(stdout_layer)
                .with(file_layer)
                .try_init()
                .is_ok()
        }
        LogFormat::Pretty => {
            let stdout_layer = tracing_subscriber::fmt::layer().pretty();
            let file_layer = file_writer.map(|w| {
                tracing_subscriber::fmt::layer()
                    .compact()
                    .with_ansi(false)
                    .with_writer(w)
            });
            tracing_subscriber::registry()
                .with(filter)
                .with(otlp_layer)
                .with(stdout_layer)
                .with(file_layer)
                .try_init()
                .is_ok()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn daily_file_writer_resolves_and_writes_rotated_log() {
        let dir = std::env::temp_dir().join(format!(
            "syathir_log_test_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let base = dir.join("logs/app.log");
        assert_eq!(
            DailyFileMakeWriter::resolve_path(&base, true, "2026-12-15"),
            dir.join("logs/app-2026-12-15.log")
        );
        assert_eq!(
            DailyFileMakeWriter::resolve_path(&base, false, "2026-12-15"),
            base
        );

        let maker = DailyFileMakeWriter::new(base.clone(), true);
        let mut w = maker.make_writer();
        writeln!(w, "hello syathir log").unwrap();
        w.flush().unwrap();

        let today = Utc::now().format("%Y-%m-%d").to_string();
        let written = fs::read_to_string(dir.join(format!("logs/app-{today}.log"))).unwrap();
        assert!(written.contains("hello syathir log"));
        let _ = fs::remove_dir_all(&dir);
    }
}
