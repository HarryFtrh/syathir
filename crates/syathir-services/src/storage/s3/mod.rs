#[cfg(feature = "s3")]
use super::*;

#[cfg(feature = "s3")]
mod sigv4;
#[cfg(feature = "s3")]
mod xml;

#[cfg(feature = "s3")]
use sigv4::{
    is_loopback_host, resolve_s3_endpoint, sha256_hex, strip_host_port, validate_s3_identifier,
};
#[cfg(feature = "s3")]
use xml::{escape_xml_text, parse_list_objects_v2_xml, unescape_xml};

/// Configuration for connecting to an S3 or S3-compatible object storage bucket.
#[derive(Clone)]
pub struct S3Config {
    pub bucket: String,
    pub region: String,
    pub endpoint: Option<String>,
    pub access_key: String,
    pub secret_key: String,
    pub session_token: Option<String>,
    pub path_style: bool,
}

impl std::fmt::Debug for S3Config {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("S3Config")
            .field("bucket", &self.bucket)
            .field("region", &self.region)
            .field("endpoint", &self.endpoint)
            .field("access_key", &"[REDACTED]")
            .field("secret_key", &"[REDACTED]")
            .field(
                "session_token",
                &self.session_token.as_ref().map(|_| "[REDACTED]"),
            )
            .field("path_style", &self.path_style)
            .finish()
    }
}

impl S3Config {
    pub fn new(
        bucket: impl Into<String>,
        region: impl Into<String>,
        access_key: impl Into<String>,
        secret_key: impl Into<String>,
    ) -> Self {
        Self {
            bucket: bucket.into(),
            region: region.into(),
            endpoint: None,
            access_key: access_key.into(),
            secret_key: secret_key.into(),
            session_token: None,
            path_style: false,
        }
    }

    pub fn from_env() -> Option<Self> {
        let bucket = std::env::var("S3_BUCKET")
            .or_else(|_| std::env::var("AWS_BUCKET"))
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())?;
        let access_key = std::env::var("S3_ACCESS_KEY_ID")
            .or_else(|_| std::env::var("AWS_ACCESS_KEY_ID"))
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())?;
        let secret_key = std::env::var("S3_SECRET_ACCESS_KEY")
            .or_else(|_| std::env::var("AWS_SECRET_ACCESS_KEY"))
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())?;
        let region = std::env::var("S3_REGION")
            .or_else(|_| std::env::var("AWS_DEFAULT_REGION"))
            .or_else(|_| std::env::var("AWS_REGION"))
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "us-east-1".to_string());

        let mut cfg = Self::new(bucket, region, access_key, secret_key);

        if let Some(ep) = std::env::var("S3_ENDPOINT")
            .or_else(|_| std::env::var("AWS_ENDPOINT_URL"))
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
        {
            cfg = cfg.endpoint(ep);
        }

        if let Some(token) = std::env::var("S3_SESSION_TOKEN")
            .or_else(|_| std::env::var("AWS_SESSION_TOKEN"))
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
        {
            cfg = cfg.with_session_token(token);
        }

        let path_style = std::env::var("S3_PATH_STYLE")
            .or_else(|_| std::env::var("AWS_USE_PATH_STYLE_ENDPOINT"))
            .ok()
            .is_some_and(|v| {
                matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes")
            });
        cfg.path_style = path_style;

        Some(cfg)
    }

    pub fn endpoint(mut self, endpoint: impl Into<String>) -> Self {
        self.endpoint = Some(endpoint.into());
        self
    }

    pub fn with_session_token(mut self, token: impl Into<String>) -> Self {
        let trimmed = token.into().trim().to_string();
        self.session_token = if trimmed.is_empty() {
            None
        } else {
            Some(trimmed)
        };
        self
    }

    pub fn path_style(mut self, enabled: bool) -> Self {
        self.path_style = enabled;
        self
    }
}

/// Storage driver backed by Amazon S3 or an S3-compatible service using AWS SigV4.
#[cfg(feature = "s3")]
pub struct S3Driver {
    pub(super) client: reqwest::Client,
    pub(super) config: S3Config,
    pub(super) scheme: String,
    pub(super) host: String,
    pub(super) base_path: String,
}

#[cfg(feature = "s3")]
const S3_MULTIPART_PART_SIZE: usize = 5 * 1024 * 1024;

#[cfg(feature = "s3")]
const S3_MULTIPART_MAX_PARTS: usize = 10_000;

#[cfg(feature = "s3")]
async fn read_up_to(
    reader: &mut (dyn tokio::io::AsyncRead + Unpin + Send),
    buf: &mut Vec<u8>,
    target: usize,
    clean: &str,
) -> Result<()> {
    let mut scratch = [0u8; 64 * 1024];
    while buf.len() < target {
        let remaining = target - buf.len();
        let to_read = remaining.min(scratch.len());
        let n = tokio::io::AsyncReadExt::read(reader, &mut scratch[..to_read])
            .await
            .map_err(|e| {
                SyathirError::Internal(format!("S3 put_stream read error on '{clean}': {e}"))
            })?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&scratch[..n]);
    }
    Ok(())
}

/// Returns `true` if `ip` belongs to a cloud instance metadata / link-local range
/// (`169.254.0.0/16`, `fe80::/10`, `fd00:ec2::254`, or IPv4-mapped equivalents)
/// while still permitting loopback and private RFC-1918 addresses for MinIO/LocalStack.
#[cfg(feature = "s3")]
pub(super) fn is_cloud_metadata_ip(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(v4) => v4.is_link_local(),
        std::net::IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return v4.is_link_local();
            }
            let segs = v6.segments();
            let is_link_local = (segs[0] & 0xffc0) == 0xfe80;
            let is_aws_imds_v6 = segs == [0xfd00, 0x0ec2, 0, 0, 0, 0, 0, 0x0254];
            is_link_local || is_aws_imds_v6
        }
    }
}

/// DNS resolver for S3 clients that blocks cloud metadata IPs while allowing
/// loopback and private-network endpoints (e.g., MinIO, LocalStack, internal S3 gateways).
#[cfg(feature = "s3")]
struct MetadataBlockingDnsResolver;

#[cfg(feature = "s3")]
impl reqwest::dns::Resolve for MetadataBlockingDnsResolver {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let host = name.as_str().to_string();
        Box::pin(async move {
            let addrs: Vec<std::net::SocketAddr> = tokio::net::lookup_host((host.as_str(), 0))
                .await
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error + Send + Sync>)?
                .collect();
            if addrs.is_empty() {
                return Err(Box::new(std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    format!("DNS resolution returned no addresses for '{host}'"),
                ))
                    as Box<dyn std::error::Error + Send + Sync>);
            }
            for addr in &addrs {
                if is_cloud_metadata_ip(addr.ip()) {
                    return Err(Box::new(std::io::Error::new(
                        std::io::ErrorKind::PermissionDenied,
                        format!(
                            "S3 endpoint '{host}' resolved to blocked cloud metadata IP {}",
                            addr.ip()
                        ),
                    ))
                        as Box<dyn std::error::Error + Send + Sync>);
                }
            }
            Ok(Box::new(addrs.into_iter()) as reqwest::dns::Addrs)
        })
    }
}

#[cfg(feature = "s3")]
impl S3Driver {
    pub fn new(config: S3Config) -> Result<Self> {
        let _bucket = validate_s3_identifier(&config.bucket, "bucket name")?;
        let _region = validate_s3_identifier(&config.region, "region")?;
        if config.access_key.trim().is_empty() || config.secret_key.trim().is_empty() {
            return Err(SyathirError::Config(
                "S3 access_key and secret_key must be non-empty".into(),
            ));
        }

        let (scheme, host, base_path) = resolve_s3_endpoint(&config)?;
        if let Ok(ip) = strip_host_port(&host).parse::<std::net::IpAddr>() {
            if is_cloud_metadata_ip(ip) {
                return Err(SyathirError::Config(format!(
                    "S3 endpoint IP '{ip}' is in a blocked cloud metadata range"
                )));
            }
        }

        let connect_timeout_secs = syathir_core::env_parse("S3_CONNECT_TIMEOUT_SECS", 10u64)
            .unwrap_or(10)
            .max(1);
        let timeout_secs = syathir_core::env_parse("S3_TIMEOUT_SECS", 120u64)
            .unwrap_or(120)
            .max(1);
        let mut builder = reqwest::Client::builder()
            .connect_timeout(std::time::Duration::from_secs(connect_timeout_secs))
            .timeout(std::time::Duration::from_secs(timeout_secs))
            .redirect(reqwest::redirect::Policy::none())
            .dns_resolver(std::sync::Arc::new(MetadataBlockingDnsResolver));

        if is_loopback_host(&host) {
            builder = builder.no_proxy();
        }

        let client = builder
            .build()
            .map_err(|e| SyathirError::Config(format!("Failed to build S3 HTTP client: {e}")))?;

        Ok(Self {
            client,
            config,
            scheme,
            host,
            base_path,
        })
    }

    async fn put_owned(&self, path: &str, bytes: Vec<u8>) -> Result<()> {
        let clean = validate_relative_path(path)?;
        let uri = self.canonical_object_uri(clean);
        let payload_hash = sha256_hex(&bytes);
        let (url, amz_date, content_sha, auth) =
            self.sign_request("PUT", &uri, &[], &payload_hash, chrono::Utc::now())?;

        let resp = self
            .apply_auth_headers(self.client.put(&url), &amz_date, &content_sha, &auth)
            .body(bytes)
            .send()
            .await
            .map_err(|e| {
                SyathirError::Internal(format!("S3 put error on '{clean}': {}", e.without_url()))
            })?;

        let status = resp.status().as_u16();
        if !(200..=299).contains(&status) {
            return Err(SyathirError::Internal(format!(
                "S3 put_object unexpected status {status} on '{clean}'"
            )));
        }
        Ok(())
    }

    async fn read_bounded_xml(
        mut resp: reqwest::Response,
        max_bytes: usize,
        context: &str,
    ) -> Result<String> {
        let mut buf = Vec::new();
        while let Some(chunk) = resp.chunk().await.map_err(|e| {
            SyathirError::Internal(format!("{context} body read error: {}", e.without_url()))
        })? {
            if buf.len().saturating_add(chunk.len()) > max_bytes {
                return Err(SyathirError::Internal(format!(
                    "{context} response exceeded maximum allowed size ({max_bytes} bytes)"
                )));
            }
            buf.extend_from_slice(&chunk);
        }
        String::from_utf8(buf)
            .map_err(|e| SyathirError::Internal(format!("{context} non-UTF-8 response: {e}")))
    }

    async fn create_multipart_upload(&self, clean: &str) -> Result<String> {
        let uri = self.canonical_object_uri(clean);
        let empty_hash = sha256_hex(&[]);
        let (url, amz_date, content_sha, auth) = self.sign_request(
            "POST",
            &uri,
            &[("uploads", "")],
            &empty_hash,
            chrono::Utc::now(),
        )?;
        let resp = self
            .apply_auth_headers(self.client.post(&url), &amz_date, &content_sha, &auth)
            .send()
            .await
            .map_err(|e| {
                SyathirError::Internal(format!(
                    "S3 create_multipart_upload error on '{clean}': {}",
                    e.without_url()
                ))
            })?;
        let status = resp.status().as_u16();
        if !(200..=299).contains(&status) {
            return Err(SyathirError::Internal(format!(
                "S3 create_multipart_upload unexpected status {status} on '{clean}'"
            )));
        }
        let xml = Self::read_bounded_xml(
            resp,
            1024 * 1024,
            &format!("S3 create_multipart_upload on '{clean}'"),
        )
        .await?;
        let start = xml.find("<UploadId>").ok_or_else(|| {
            SyathirError::Internal(format!(
                "S3 create_multipart_upload response missing <UploadId> on '{clean}'"
            ))
        })?;
        let after = &xml[start + 10..];
        let end = after.find("</UploadId>").ok_or_else(|| {
            SyathirError::Internal(format!(
                "S3 create_multipart_upload response missing </UploadId> on '{clean}'"
            ))
        })?;
        let upload_id = unescape_xml(&after[..end]);
        if upload_id.is_empty() {
            return Err(SyathirError::Internal(format!(
                "S3 create_multipart_upload returned empty UploadId on '{clean}'"
            )));
        }
        Ok(upload_id)
    }

    async fn upload_part(
        &self,
        clean: &str,
        upload_id: &str,
        part_number: usize,
        bytes: Vec<u8>,
    ) -> Result<String> {
        let uri = self.canonical_object_uri(clean);
        let part_str = part_number.to_string();
        let payload_hash = sha256_hex(&bytes);
        let (url, amz_date, content_sha, auth) = self.sign_request(
            "PUT",
            &uri,
            &[("partNumber", part_str.as_str()), ("uploadId", upload_id)],
            &payload_hash,
            chrono::Utc::now(),
        )?;
        let resp = self
            .apply_auth_headers(self.client.put(&url), &amz_date, &content_sha, &auth)
            .body(bytes)
            .send()
            .await
            .map_err(|e| {
                SyathirError::Internal(format!(
                    "S3 upload_part {part_number} error on '{clean}': {}",
                    e.without_url()
                ))
            })?;
        let status = resp.status().as_u16();
        if !(200..=299).contains(&status) {
            return Err(SyathirError::Internal(format!(
                "S3 upload_part {part_number} unexpected status {status} on '{clean}'"
            )));
        }
        let etag = resp
            .headers()
            .get(reqwest::header::ETAG)
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                SyathirError::Internal(format!(
                    "S3 upload_part {part_number} response missing ETag on '{clean}'"
                ))
            })?;
        Ok(etag.to_string())
    }

    async fn complete_multipart_upload(
        &self,
        clean: &str,
        upload_id: &str,
        parts: &[(usize, String)],
    ) -> Result<()> {
        let uri = self.canonical_object_uri(clean);
        let mut xml = String::from("<CompleteMultipartUpload>");
        for (part_num, etag) in parts {
            xml.push_str("<Part><PartNumber>");
            xml.push_str(&part_num.to_string());
            xml.push_str("</PartNumber><ETag>");
            xml.push_str(&escape_xml_text(etag));
            xml.push_str("</ETag></Part>");
        }
        xml.push_str("</CompleteMultipartUpload>");

        let payload_hash = sha256_hex(xml.as_bytes());
        let (url, amz_date, content_sha, auth) = self.sign_request(
            "POST",
            &uri,
            &[("uploadId", upload_id)],
            &payload_hash,
            chrono::Utc::now(),
        )?;
        let resp = self
            .apply_auth_headers(self.client.post(&url), &amz_date, &content_sha, &auth)
            .header(reqwest::header::CONTENT_TYPE, "application/xml")
            .body(xml)
            .send()
            .await
            .map_err(|e| {
                SyathirError::Internal(format!(
                    "S3 complete_multipart_upload error on '{clean}': {}",
                    e.without_url()
                ))
            })?;
        let status = resp.status().as_u16();
        let body = Self::read_bounded_xml(
            resp,
            1024 * 1024,
            &format!("S3 complete_multipart_upload on '{clean}'"),
        )
        .await
        .unwrap_or_default();
        if !(200..=299).contains(&status) || body.contains("<Error>") {
            return Err(SyathirError::Internal(format!(
                "S3 complete_multipart_upload failed with status {status} on '{clean}'"
            )));
        }
        Ok(())
    }

    async fn abort_multipart_upload(&self, clean: &str, upload_id: &str) {
        let uri = self.canonical_object_uri(clean);
        let empty_hash = sha256_hex(&[]);
        if let Ok((url, amz_date, content_sha, auth)) = self.sign_request(
            "DELETE",
            &uri,
            &[("uploadId", upload_id)],
            &empty_hash,
            chrono::Utc::now(),
        ) {
            if let Err(e) = self
                .apply_auth_headers(self.client.delete(&url), &amz_date, &content_sha, &auth)
                .send()
                .await
            {
                tracing::warn!(
                    key = %clean,
                    upload_id = %upload_id,
                    error = %e.without_url(),
                    "Failed to abort S3 multipart upload"
                );
            }
        }
    }
}

#[cfg(feature = "s3")]
#[async_trait]
impl Driver for S3Driver {
    fn url(&self, path: &str) -> Result<String> {
        let clean = validate_relative_path(path)?;
        let uri = self.canonical_object_uri(clean);
        Ok(format!("{}://{}{}", self.scheme, self.host, uri))
    }

    async fn temporary_url(&self, path: &str, expires_in: std::time::Duration) -> Result<String> {
        let clean = validate_relative_path(path)?;
        self.presign_url("GET", clean, expires_in.as_secs(), chrono::Utc::now())
    }

    async fn temporary_upload_url(
        &self,
        path: &str,
        expires_in: std::time::Duration,
    ) -> Result<String> {
        let clean = validate_relative_path(path)?;
        self.presign_url("PUT", clean, expires_in.as_secs(), chrono::Utc::now())
    }

    async fn put(&self, path: &str, bytes: &[u8]) -> Result<()> {
        self.put_owned(path, bytes.to_vec()).await
    }

    async fn get(&self, path: &str) -> Result<Vec<u8>> {
        use futures_util::StreamExt;

        let clean = validate_relative_path(path)?;
        let uri = self.canonical_object_uri(clean);
        let empty_hash = sha256_hex(&[]);
        let (url, amz_date, content_sha, auth) =
            self.sign_request("GET", &uri, &[], &empty_hash, chrono::Utc::now())?;
        let default_max = syathir_core::env_parse("STORAGE_MAX_STREAM_BYTES", 64u64 * 1024 * 1024)
            .unwrap_or(64 * 1024 * 1024);
        let max_bytes = syathir_core::env_parse("S3_MAX_GET_BYTES", default_max)
            .unwrap_or(default_max)
            .max(1024);

        let resp = self
            .apply_auth_headers(self.client.get(&url), &amz_date, &content_sha, &auth)
            .send()
            .await
            .map_err(|e| {
                SyathirError::Internal(format!(
                    "S3 get_object error on '{clean}': {}",
                    e.without_url()
                ))
            })?;

        match resp.status().as_u16() {
            200..=299 => {
                if let Some(content_len) = resp.content_length() {
                    if content_len > max_bytes {
                        return Err(SyathirError::Validation(format!(
                            "S3 object '{clean}' size ({content_len} bytes) exceeds S3_MAX_GET_BYTES ({max_bytes} bytes); use get_stream() instead"
                        )));
                    }
                }
                let initial_cap = resp
                    .content_length()
                    .map_or(0, |n| (n as usize).min(1024 * 1024));
                let mut buf = Vec::with_capacity(initial_cap);
                let mut stream = resp.bytes_stream();
                while let Some(chunk_res) = stream.next().await {
                    let chunk = chunk_res.map_err(|e| {
                        SyathirError::Internal(format!(
                            "S3 get_object read error on '{clean}': {}",
                            e.without_url()
                        ))
                    })?;
                    if (buf.len() as u64).saturating_add(chunk.len() as u64) > max_bytes {
                        return Err(SyathirError::Validation(format!(
                            "S3 object '{clean}' exceeds S3_MAX_GET_BYTES ({max_bytes} bytes); use get_stream() instead"
                        )));
                    }
                    buf.extend_from_slice(&chunk);
                }
                Ok(buf)
            }
            404 => Err(SyathirError::NotFound(format!(
                "S3 object not found '{clean}'"
            ))),
            status => Err(SyathirError::Internal(format!(
                "S3 get_object unexpected status {status} on '{clean}'"
            ))),
        }
    }

    async fn delete(&self, path: &str) -> Result<()> {
        let clean = validate_relative_path(path)?;
        let uri = self.canonical_object_uri(clean);
        let empty_hash = sha256_hex(&[]);
        let (url, amz_date, content_sha, auth) =
            self.sign_request("DELETE", &uri, &[], &empty_hash, chrono::Utc::now())?;

        let resp = self
            .apply_auth_headers(self.client.delete(&url), &amz_date, &content_sha, &auth)
            .send()
            .await
            .map_err(|e| {
                SyathirError::Internal(format!("S3 delete error on '{clean}': {}", e.without_url()))
            })?;

        let status = resp.status().as_u16();
        if !(200..=299).contains(&status) && status != 404 {
            return Err(SyathirError::Internal(format!(
                "S3 delete_object unexpected status {status} on '{clean}'"
            )));
        }
        Ok(())
    }

    async fn size(&self, path: &str) -> Result<u64> {
        let clean = validate_relative_path(path)?;
        let uri = self.canonical_object_uri(clean);
        let empty_hash = sha256_hex(&[]);
        let (url, amz_date, content_sha, auth) =
            self.sign_request("HEAD", &uri, &[], &empty_hash, chrono::Utc::now())?;

        let resp = self
            .apply_auth_headers(self.client.head(&url), &amz_date, &content_sha, &auth)
            .send()
            .await
            .map_err(|e| {
                SyathirError::Internal(format!(
                    "S3 head_object error on '{clean}': {}",
                    e.without_url()
                ))
            })?;

        match resp.status().as_u16() {
            200..=299 => {
                let len = resp
                    .headers()
                    .get(reqwest::header::CONTENT_LENGTH)
                    .and_then(|v| v.to_str().ok())
                    .and_then(|s| s.parse::<u64>().ok())
                    .unwrap_or(0);
                Ok(len)
            }
            404 => Err(SyathirError::NotFound(format!(
                "S3 object not found '{clean}'"
            ))),
            status => Err(SyathirError::Internal(format!(
                "S3 head_object unexpected status {status} on '{clean}'"
            ))),
        }
    }

    async fn exists(&self, path: &str) -> Result<bool> {
        let clean = validate_relative_path(path)?;
        let uri = self.canonical_object_uri(clean);
        let empty_hash = sha256_hex(&[]);
        let (url, amz_date, content_sha, auth) =
            self.sign_request("HEAD", &uri, &[], &empty_hash, chrono::Utc::now())?;

        let resp = self
            .apply_auth_headers(self.client.head(&url), &amz_date, &content_sha, &auth)
            .send()
            .await
            .map_err(|e| {
                SyathirError::Internal(format!(
                    "S3 head_object error on '{clean}': {}",
                    e.without_url()
                ))
            })?;

        match resp.status().as_u16() {
            200..=299 => Ok(true),
            404 => Ok(false),
            status => Err(SyathirError::Internal(format!(
                "S3 head_object unexpected status {status} on '{clean}'"
            ))),
        }
    }

    async fn put_stream(
        &self,
        path: &str,
        reader: Box<dyn tokio::io::AsyncRead + Unpin + Send>,
    ) -> Result<()> {
        self.put_stream_with_limit(path, reader, max_stream_bytes())
            .await
    }

    async fn put_stream_with_limit(
        &self,
        path: &str,
        mut reader: Box<dyn tokio::io::AsyncRead + Unpin + Send>,
        max_bytes: u64,
    ) -> Result<()> {
        let clean = validate_relative_path(path)?;
        let first_limit =
            (max_bytes.saturating_add(1)).min((S3_MULTIPART_PART_SIZE + 1) as u64) as usize;
        let mut first_buf = Vec::with_capacity(first_limit.min(64 * 1024));
        Box::pin(read_up_to(&mut *reader, &mut first_buf, first_limit, clean)).await?;

        let mut total_read = first_buf.len() as u64;
        if total_read > max_bytes {
            return Err(SyathirError::Validation(format!(
                "Upload stream exceeds maximum allowed size ({max_bytes} bytes)"
            )));
        }

        if first_buf.len() <= S3_MULTIPART_PART_SIZE {
            return self.put_owned(clean, first_buf).await;
        }

        let mut carry = first_buf.split_off(S3_MULTIPART_PART_SIZE);
        let upload_id = self.create_multipart_upload(clean).await?;

        let upload_result: Result<()> = Box::pin(async {
            let mut completed_parts: Vec<(usize, String)> = Vec::new();
            let etag1 = self.upload_part(clean, &upload_id, 1, first_buf).await?;
            completed_parts.push((1, etag1));

            let mut part_number = 2usize;
            loop {
                if carry.is_empty() {
                    break;
                }
                if part_number > S3_MULTIPART_MAX_PARTS {
                    return Err(SyathirError::Validation(format!(
                        "S3 multipart upload exceeded maximum {S3_MULTIPART_MAX_PARTS} parts on '{clean}'"
                    )));
                }
                let mut part_buf = std::mem::take(&mut carry);
                let prev_len = part_buf.len();
                let remaining_allowed = max_bytes.saturating_sub(total_read).saturating_add(1);
                let target = (part_buf.len() as u64)
                    .saturating_add(remaining_allowed)
                    .min((S3_MULTIPART_PART_SIZE + 1) as u64) as usize;
                Box::pin(read_up_to(&mut *reader, &mut part_buf, target, clean)).await?;
                total_read = total_read.saturating_add((part_buf.len() - prev_len) as u64);
                if total_read > max_bytes {
                    return Err(SyathirError::Validation(format!(
                        "Upload stream exceeds maximum allowed size ({max_bytes} bytes)"
                    )));
                }
                if part_buf.len() > S3_MULTIPART_PART_SIZE {
                    carry = part_buf.split_off(S3_MULTIPART_PART_SIZE);
                }
                let etag = self
                    .upload_part(clean, &upload_id, part_number, part_buf)
                    .await?;
                completed_parts.push((part_number, etag));
                part_number += 1;
            }

            self.complete_multipart_upload(clean, &upload_id, &completed_parts)
                .await
        })
        .await;

        if let Err(err) = upload_result {
            self.abort_multipart_upload(clean, &upload_id).await;
            return Err(err);
        }
        Ok(())
    }

    async fn get_stream(&self, path: &str) -> Result<Box<dyn tokio::io::AsyncRead + Unpin + Send>> {
        let clean = validate_relative_path(path)?;
        let uri = self.canonical_object_uri(clean);
        let empty_hash = sha256_hex(&[]);
        let (url, amz_date, content_sha, auth) =
            self.sign_request("GET", &uri, &[], &empty_hash, chrono::Utc::now())?;

        let resp = self
            .apply_auth_headers(self.client.get(&url), &amz_date, &content_sha, &auth)
            .send()
            .await
            .map_err(|e| {
                SyathirError::Internal(format!(
                    "S3 get_object_stream error on '{clean}': {}",
                    e.without_url()
                ))
            })?;

        match resp.status().as_u16() {
            200..=299 => {
                let reader = S3StreamReader {
                    stream: Box::pin(resp.bytes_stream()),
                    buffer: bytes::Bytes::new(),
                };
                Ok(Box::new(reader))
            }
            404 => Err(SyathirError::NotFound(format!(
                "S3 object not found '{clean}'"
            ))),
            status => Err(SyathirError::Internal(format!(
                "S3 get_object_stream unexpected status {status} on '{clean}'"
            ))),
        }
    }

    async fn list(&self, prefix: &str) -> Result<Vec<String>> {
        let clean = if prefix.trim().is_empty() {
            String::new()
        } else {
            validate_relative_path(prefix)?.to_string()
        };
        let uri = self.canonical_object_uri("");
        let empty_hash = sha256_hex(&[]);
        let max_pages = syathir_core::env_parse("S3_LIST_MAX_PAGES", 1_000usize)
            .unwrap_or(1_000)
            .max(1);
        let max_keys = syathir_core::env_parse("S3_LIST_MAX_KEYS", 100_000usize)
            .unwrap_or(100_000)
            .max(1);
        let mut keys = Vec::new();
        let mut continuation: Option<String> = None;
        let mut pages = 0usize;

        loop {
            pages += 1;
            if pages > max_pages {
                return Err(SyathirError::Internal(format!(
                    "S3 list exceeded S3_LIST_MAX_PAGES ({max_pages})"
                )));
            }
            let mut params: Vec<(&str, &str)> = vec![("list-type", "2")];
            if !clean.is_empty() {
                params.push(("prefix", clean.as_str()));
            }
            if let Some(ref tok) = continuation {
                params.push(("continuation-token", tok.as_str()));
            }

            let (url, amz_date, content_sha, auth) =
                self.sign_request("GET", &uri, &params, &empty_hash, chrono::Utc::now())?;

            let resp = self
                .apply_auth_headers(self.client.get(&url), &amz_date, &content_sha, &auth)
                .send()
                .await
                .map_err(|e| {
                    SyathirError::Internal(format!("S3 list error: {}", e.without_url()))
                })?;

            let status = resp.status().as_u16();
            if !(200..=299).contains(&status) {
                return Err(SyathirError::Internal(format!(
                    "S3 list unexpected status {status}"
                )));
            }
            const S3_LIST_MAX_PAGE_BYTES: usize = 16 * 1024 * 1024;
            let mut raw = Vec::new();
            let mut resp = resp;
            while let Some(chunk) = resp.chunk().await.map_err(|e| {
                SyathirError::Internal(format!("S3 list read error: {}", e.without_url()))
            })? {
                if raw.len().saturating_add(chunk.len()) > S3_LIST_MAX_PAGE_BYTES {
                    return Err(SyathirError::Internal(format!(
                        "S3 list response page exceeded {S3_LIST_MAX_PAGE_BYTES} bytes"
                    )));
                }
                raw.extend_from_slice(&chunk);
            }
            let body = String::from_utf8_lossy(&raw).into_owned();
            let (page_keys, next_token) = parse_list_objects_v2_xml(&body);
            if keys.len().saturating_add(page_keys.len()) > max_keys {
                return Err(SyathirError::Internal(format!(
                    "S3 list exceeded S3_LIST_MAX_KEYS ({max_keys})"
                )));
            }
            keys.extend(page_keys);

            match next_token {
                Some(tok) => {
                    if continuation.as_deref() == Some(tok.as_str()) {
                        return Err(SyathirError::Internal(
                            "S3 list pagination returned repeated continuation token".into(),
                        ));
                    }
                    continuation = Some(tok);
                }
                None => break,
            }
        }

        Ok(keys)
    }
}

#[cfg(feature = "s3")]
struct S3StreamReader {
    stream: std::pin::Pin<
        Box<
            dyn futures_util::Stream<Item = std::result::Result<bytes::Bytes, reqwest::Error>>
                + Send,
        >,
    >,
    buffer: bytes::Bytes,
}

#[cfg(feature = "s3")]
impl tokio::io::AsyncRead for S3StreamReader {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        loop {
            if !self.buffer.is_empty() {
                let to_read = self.buffer.len().min(buf.remaining());
                buf.put_slice(&self.buffer[..to_read]);
                self.buffer = self.buffer.slice(to_read..);
                return std::task::Poll::Ready(Ok(()));
            }

            match self.stream.as_mut().poll_next(cx) {
                std::task::Poll::Ready(Some(Ok(chunk))) => {
                    self.buffer = chunk;
                }
                std::task::Poll::Ready(Some(Err(err))) => {
                    return std::task::Poll::Ready(Err(std::io::Error::other(
                        err.without_url().to_string(),
                    )));
                }
                std::task::Poll::Ready(None) => {
                    return std::task::Poll::Ready(Ok(()));
                }
                std::task::Poll::Pending => return std::task::Poll::Pending,
            }
        }
    }
}

#[cfg(all(test, feature = "s3"))]
mod tests;
