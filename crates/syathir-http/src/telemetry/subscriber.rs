use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;

use chrono::Utc;
use tracing_subscriber::fmt::MakeWriter;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::EnvFilter;

use crate::telemetry::otlp::{OtlpConfig, OtlpLayer};

/// Enumeration of `LogFormat` variants for subscriber.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogFormat {
    Pretty,

    Json,

    Compact,
}

/// Configuration options for `TelemetryConfig` in subscriber.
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
        let format_str =
            syathir_core::env_or("LOG_FORMAT", if is_prod { "json" } else { "pretty" });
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
            if cfg.server.env.is_production_like() {
                "json"
            } else {
                "pretty"
            },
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

const LOG_WRITER_CHANNEL_CAPACITY: usize = 4096;

static DROPPED_LOG_EVENTS: AtomicU64 = AtomicU64::new(0);

/// Returns the cumulative number of file-log writes dropped due to channel backpressure.
pub fn dropped_log_events() -> u64 {
    DROPPED_LOG_EVENTS.load(Ordering::Relaxed)
}

#[cfg(feature = "otlp")]
static OTLP_EXPORTER_HANDLE: std::sync::OnceLock<crate::telemetry::otlp::OtlpExporterHandle> =
    std::sync::OnceLock::new();

/// Returns the active global [`crate::telemetry::otlp::OtlpExporterHandle`] registered by
/// [`init_subscriber`], if OTLP export was started.
#[cfg(feature = "otlp")]
pub fn otlp_handle() -> Option<crate::telemetry::otlp::OtlpExporterHandle> {
    OTLP_EXPORTER_HANDLE.get().cloned()
}

/// Flushes any buffered OTLP spans registered by [`init_subscriber`], returning the number of
/// spans flushed (or `0` if OTLP is not active).
#[cfg(feature = "otlp")]
pub async fn flush_otlp() -> usize {
    match OTLP_EXPORTER_HANDLE.get() {
        Some(handle) => handle.flush_now().await,
        None => 0,
    }
}

enum LogWriterMsg {
    Bytes(Vec<u8>),
    Flush(Option<mpsc::SyncSender<()>>),
}

struct DailyFileState {
    date_tag: String,
    file: Option<File>,
}

#[derive(Clone)]
struct DailyFileMakeWriter {
    tx: mpsc::SyncSender<LogWriterMsg>,
}

impl DailyFileMakeWriter {
    fn new(base_path: PathBuf, rotate_daily: bool) -> Self {
        let (tx, rx) = mpsc::sync_channel::<LogWriterMsg>(LOG_WRITER_CHANNEL_CAPACITY);
        let _ = std::thread::Builder::new()
            .name("syathir-log-writer".to_string())
            .spawn(move || {
                Self::writer_loop(base_path, rotate_daily, rx);
            });
        Self { tx }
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

    fn ensure_open(base_path: &Path, rotate_daily: bool, state: &mut DailyFileState) {
        let today = if rotate_daily {
            Utc::now().format("%Y-%m-%d").to_string()
        } else {
            String::new()
        };
        if state.file.is_none() || (rotate_daily && state.date_tag != today) {
            let target = Self::resolve_path(base_path, rotate_daily, &today);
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
            state.file = opts.open(&target).ok();
            state.date_tag = today;
        }
    }

    fn writer_loop(base_path: PathBuf, rotate_daily: bool, rx: mpsc::Receiver<LogWriterMsg>) {
        let mut state = DailyFileState {
            date_tag: String::new(),
            file: None,
        };
        while let Ok(msg) = rx.recv() {
            match msg {
                LogWriterMsg::Bytes(buf) => {
                    Self::ensure_open(&base_path, rotate_daily, &mut state);
                    if let Some(ref mut f) = state.file {
                        let _ = f.write_all(&buf);
                    }
                }
                LogWriterMsg::Flush(ack) => {
                    if let Some(ref mut f) = state.file {
                        let _ = f.flush();
                    }
                    if let Some(ack) = ack {
                        let _ = ack.try_send(());
                    }
                }
            }
        }
        if let Some(ref mut f) = state.file {
            let _ = f.flush();
        }
    }

    fn write_bytes(&self, buf: &[u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        // Non-blocking send so logging never stalls Tokio worker threads or deadlocks
        // under backpressure; excess events are dropped if the bounded queue is full.
        if self.tx.try_send(LogWriterMsg::Bytes(buf.to_vec())).is_err() {
            DROPPED_LOG_EVENTS.fetch_add(1, Ordering::Relaxed);
        }
        Ok(buf.len())
    }

    fn flush_file(&self) -> io::Result<()> {
        let _ = self.tx.try_send(LogWriterMsg::Flush(None));
        Ok(())
    }

    #[cfg(test)]
    fn flush_sync(&self) {
        let (ack_tx, ack_rx) = mpsc::sync_channel(1);
        if self.tx.try_send(LogWriterMsg::Flush(Some(ack_tx))).is_ok() {
            let _ = ack_rx.recv_timeout(std::time::Duration::from_secs(2));
        }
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
            let (layer, handle) = OtlpLayer::spawn_exporter(otlp_cfg);
            let _ = OTLP_EXPORTER_HANDLE.set(handle);
            Some(layer)
        } else {
            eprintln!(
                "syathir-http: OTLP exporter is configured (endpoint={}), \
                 but no active Tokio runtime was found; call init_subscriber inside an async runtime.",
                otlp_cfg.endpoint
            );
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
        maker.flush_sync();

        let today = Utc::now().format("%Y-%m-%d").to_string();
        let written = fs::read_to_string(dir.join(format!("logs/app-{today}.log"))).unwrap();
        assert!(written.contains("hello syathir log"));
        let _ = fs::remove_dir_all(&dir);
    }
}
