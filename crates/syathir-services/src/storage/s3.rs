#[cfg(feature = "s3")]
use super::*;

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
            .map(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
            .unwrap_or(false);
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

#[cfg(feature = "s3")]
pub struct S3Driver {
    client: reqwest::Client,
    config: S3Config,
    scheme: String,
    host: String,
    base_path: String,
}

#[cfg(feature = "s3")]
fn validate_s3_identifier(value: &str, label: &str) -> Result<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(SyathirError::Config(format!("S3 {label} cannot be empty")));
    }
    if trimmed.contains("..")
        || trimmed
            .chars()
            .any(|c| matches!(c, '/' | '?' | '#' | '\\') || c.is_whitespace() || c.is_control())
    {
        return Err(SyathirError::Config(format!(
            "Invalid S3 {label} '{trimmed}': must not contain '/', '?', '#', whitespace, or '..'"
        )));
    }
    Ok(trimmed.to_string())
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

        let connect_timeout_secs = syathir_core::env_parse("S3_CONNECT_TIMEOUT_SECS", 10u64)
            .unwrap_or(10)
            .max(1);
        let timeout_secs = syathir_core::env_parse("S3_TIMEOUT_SECS", 120u64)
            .unwrap_or(120)
            .max(1);
        let mut builder = reqwest::Client::builder()
            .connect_timeout(std::time::Duration::from_secs(connect_timeout_secs))
            .timeout(std::time::Duration::from_secs(timeout_secs))
            .redirect(reqwest::redirect::Policy::none());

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

    fn base_url(&self) -> String {
        if self.base_path.is_empty() {
            format!("{}://{}", self.scheme, self.host)
        } else {
            format!("{}://{}{}", self.scheme, self.host, self.base_path)
        }
    }

    fn canonical_object_uri(&self, clean_key: &str) -> String {
        let mut uri = String::new();
        if !self.base_path.is_empty() {
            for seg in self.base_path.trim_matches('/').split('/') {
                if !seg.is_empty() {
                    uri.push('/');
                    uri.push_str(&aws_uri_encode(seg));
                }
            }
        }
        if !clean_key.is_empty() {
            for seg in clean_key.split('/') {
                uri.push('/');
                uri.push_str(&aws_uri_encode(seg));
            }
        }
        if uri.is_empty() {
            uri.push('/');
        }
        uri
    }

    fn active_session_token(&self) -> Option<&str> {
        self.config
            .session_token
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
    }

    fn apply_auth_headers(
        &self,
        req: reqwest::RequestBuilder,
        amz_date: &str,
        content_sha: &str,
        auth: &str,
    ) -> reqwest::RequestBuilder {
        let req = req
            .header("x-amz-date", amz_date)
            .header("x-amz-content-sha256", content_sha)
            .header("authorization", auth);
        if let Some(token) = self.active_session_token() {
            req.header("x-amz-security-token", token)
        } else {
            req
        }
    }

    fn sign_request(
        &self,
        method: &str,
        canonical_uri: &str,
        query_params: &[(&str, &str)],
        payload_hash: &str,
        now: chrono::DateTime<chrono::Utc>,
    ) -> Result<(String, String, String, String)> {
        let amz_date = now.format("%Y%m%dT%H%M%SZ").to_string();
        let date_stamp = now.format("%Y%m%d").to_string();
        let canonical_query = build_canonical_query(query_params);

        let (canonical_headers, signed_headers) = if let Some(token) = self.active_session_token() {
            (
                format!(
                    "host:{}\nx-amz-content-sha256:{}\nx-amz-date:{}\nx-amz-security-token:{}\n",
                    self.host, payload_hash, amz_date, token
                ),
                "host;x-amz-content-sha256;x-amz-date;x-amz-security-token",
            )
        } else {
            (
                format!(
                    "host:{}\nx-amz-content-sha256:{}\nx-amz-date:{}\n",
                    self.host, payload_hash, amz_date
                ),
                "host;x-amz-content-sha256;x-amz-date",
            )
        };

        let canonical_request = format!(
            "{method}\n{canonical_uri}\n{canonical_query}\n{canonical_headers}\n{signed_headers}\n{payload_hash}"
        );
        let scope = format!("{date_stamp}/{}/s3/aws4_request", self.config.region);
        let string_to_sign = format!(
            "AWS4-HMAC-SHA256\n{amz_date}\n{scope}\n{}",
            sha256_hex(canonical_request.as_bytes())
        );

        let signing_key =
            derive_signing_key(&self.config.secret_key, &date_stamp, &self.config.region)?;
        let signature = hex::encode(hmac_sha256(&signing_key, string_to_sign.as_bytes())?);

        let authorization = format!(
            "AWS4-HMAC-SHA256 Credential={}/{}, SignedHeaders={}, Signature={}",
            self.config.access_key, scope, signed_headers, signature
        );

        let url = if canonical_query.is_empty() {
            format!("{}://{}{}", self.scheme, self.host, canonical_uri)
        } else {
            format!(
                "{}://{}{}?{}",
                self.scheme, self.host, canonical_uri, canonical_query
            )
        };

        Ok((url, amz_date, payload_hash.to_string(), authorization))
    }

    fn presign_url(
        &self,
        method: &str,
        clean_key: &str,
        expires_secs: u64,
        now: chrono::DateTime<chrono::Utc>,
    ) -> Result<String> {
        let amz_date = now.format("%Y%m%dT%H%M%SZ").to_string();
        let date_stamp = now.format("%Y%m%d").to_string();
        let scope = format!("{date_stamp}/{}/s3/aws4_request", self.config.region);
        let credential = format!("{}/{}", self.config.access_key, scope);
        let expires_str = expires_secs.clamp(1, 604_800).to_string();
        let canonical_uri = self.canonical_object_uri(clean_key);

        let mut query_params = vec![
            ("X-Amz-Algorithm", "AWS4-HMAC-SHA256"),
            ("X-Amz-Credential", credential.as_str()),
            ("X-Amz-Date", amz_date.as_str()),
            ("X-Amz-Expires", expires_str.as_str()),
            ("X-Amz-SignedHeaders", "host"),
        ];
        if let Some(token) = self.active_session_token() {
            query_params.push(("X-Amz-Security-Token", token));
        }
        let canonical_query = build_canonical_query(&query_params);
        let canonical_headers = format!("host:{}\n", self.host);
        let canonical_request = format!(
            "{method}\n{canonical_uri}\n{canonical_query}\n{canonical_headers}\nhost\nUNSIGNED-PAYLOAD"
        );
        let string_to_sign = format!(
            "AWS4-HMAC-SHA256\n{amz_date}\n{scope}\n{}",
            sha256_hex(canonical_request.as_bytes())
        );

        let signing_key =
            derive_signing_key(&self.config.secret_key, &date_stamp, &self.config.region)?;
        let signature = hex::encode(hmac_sha256(&signing_key, string_to_sign.as_bytes())?);

        Ok(format!(
            "{}://{}{}?{}&X-Amz-Signature={}",
            self.scheme, self.host, canonical_uri, canonical_query, signature
        ))
    }
}

#[cfg(feature = "s3")]
fn resolve_s3_endpoint(config: &S3Config) -> Result<(String, String, String)> {
    let bucket = config.bucket.trim();
    if let Some(raw_ep) = config
        .endpoint
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let (scheme, rest) = if let Some(r) = raw_ep.strip_prefix("https://") {
            ("https".to_string(), r)
        } else if let Some(r) = raw_ep.strip_prefix("http://") {
            ("http".to_string(), r)
        } else {
            ("https".to_string(), raw_ep)
        };
        let rest = rest.trim_end_matches('/');
        let (host_part, path_part) = match rest.split_once('/') {
            Some((h, p)) => (h, format!("/{}", p.trim_matches('/'))),
            None => (rest, String::new()),
        };
        if host_part.is_empty() {
            return Err(SyathirError::Config(format!(
                "Invalid S3 endpoint '{raw_ep}'"
            )));
        }
        if config.path_style {
            let base_path = if path_part.is_empty() {
                format!("/{bucket}")
            } else {
                format!("{path_part}/{bucket}")
            };
            Ok((scheme, host_part.to_string(), base_path))
        } else {
            Ok((scheme, format!("{bucket}.{host_part}"), path_part))
        }
    } else if config.path_style {
        Ok((
            "https".to_string(),
            format!("s3.{}.amazonaws.com", config.region.trim()),
            format!("/{bucket}"),
        ))
    } else {
        Ok((
            "https".to_string(),
            format!("{bucket}.s3.{}.amazonaws.com", config.region.trim()),
            String::new(),
        ))
    }
}

#[cfg(feature = "s3")]
fn is_loopback_host(host: &str) -> bool {
    let h = if let Some(rest) = host.strip_prefix('[') {
        rest.split_once(']').map(|(ip, _)| ip).unwrap_or(rest)
    } else if host.matches(':').count() == 1 {
        host.split(':').next().unwrap_or(host)
    } else {
        host
    };
    matches!(h, "127.0.0.1" | "localhost" | "::1")
}

#[cfg(feature = "s3")]
fn sha256_hex(data: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    hex::encode(Sha256::digest(data))
}

#[cfg(feature = "s3")]
fn hmac_sha256(key: &[u8], data: &[u8]) -> Result<Vec<u8>> {
    use hmac::{Hmac, KeyInit, Mac};
    use sha2::Sha256;
    type HmacSha256 = Hmac<Sha256>;
    let mut mac = HmacSha256::new_from_slice(key)
        .map_err(|e| SyathirError::Internal(format!("S3 SigV4 HMAC init error: {e}")))?;
    mac.update(data);
    Ok(mac.finalize().into_bytes().to_vec())
}

#[cfg(feature = "s3")]
fn derive_signing_key(secret: &str, date_stamp: &str, region: &str) -> Result<Vec<u8>> {
    let k_date = hmac_sha256(format!("AWS4{secret}").as_bytes(), date_stamp.as_bytes())?;
    let k_region = hmac_sha256(&k_date, region.as_bytes())?;
    let k_service = hmac_sha256(&k_region, b"s3")?;
    hmac_sha256(&k_service, b"aws4_request")
}

#[cfg(feature = "s3")]
fn aws_uri_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for b in input.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push('%');
            out.push_str(&format!("{b:02X}"));
        }
    }
    out
}

#[cfg(feature = "s3")]
fn build_canonical_query(params: &[(&str, &str)]) -> String {
    let mut encoded: Vec<(String, String)> = params
        .iter()
        .map(|(k, v)| (aws_uri_encode(k), aws_uri_encode(v)))
        .collect();
    encoded.sort();
    encoded
        .into_iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("&")
}

#[cfg(feature = "s3")]
fn parse_list_objects_v2_xml(xml: &str) -> (Vec<String>, Option<String>) {
    let mut keys = Vec::new();
    let mut rest = xml;
    while let Some(start) = rest.find("<Key>") {
        let after = &rest[start + 5..];
        let Some(end) = after.find("</Key>") else {
            break;
        };
        keys.push(unescape_xml(&after[..end]));
        rest = &after[end + 6..];
    }

    let next_token = xml.find("<NextContinuationToken>").and_then(|start| {
        let after = &xml[start + 23..];
        let end = after.find("</NextContinuationToken>")?;
        let tok = unescape_xml(&after[..end]);
        (!tok.is_empty()).then_some(tok)
    });

    (keys, next_token)
}

#[cfg(feature = "s3")]
fn unescape_xml(raw: &str) -> String {
    raw.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

#[cfg(feature = "s3")]
impl S3Driver {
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
}

#[cfg(feature = "s3")]
#[async_trait]
impl Driver for S3Driver {
    fn url(&self, path: &str) -> Result<String> {
        let clean = validate_relative_path(path)?;
        Ok(format!(
            "{}/{}",
            self.base_url().trim_end_matches('/'),
            clean
        ))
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
                    .map(|n| (n as usize).min(1024 * 1024))
                    .unwrap_or(0);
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
        reader: Box<dyn tokio::io::AsyncRead + Unpin + Send>,
        max_bytes: u64,
    ) -> Result<()> {
        let clean = validate_relative_path(path)?;
        let mut buf = Vec::new();
        let mut limited = tokio::io::AsyncReadExt::take(reader, max_bytes.saturating_add(1));
        tokio::io::AsyncReadExt::read_to_end(&mut limited, &mut buf)
            .await
            .map_err(|e| {
                SyathirError::Internal(format!("S3 put_stream read error on '{clean}': {e}"))
            })?;
        if (buf.len() as u64) > max_bytes {
            return Err(SyathirError::Validation(format!(
                "Upload stream exceeds maximum allowed size ({max_bytes} bytes)"
            )));
        }
        self.put_owned(clean, buf).await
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
mod tests {
    use super::*;

    #[test]
    fn s3_url_virtual_hosted_and_path_style() {
        let vh = S3Driver::new(S3Config::new(
            "my-bucket",
            "ap-southeast-1",
            "AKIAIOSFODNN7EXAMPLE",
            "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY",
        ))
        .unwrap();
        assert_eq!(
            vh.url("avatars/u1.png").unwrap(),
            "https://my-bucket.s3.ap-southeast-1.amazonaws.com/avatars/u1.png"
        );

        let ps = S3Driver::new(
            S3Config::new("my-bucket", "us-east-1", "ak", "sk")
                .endpoint("http://127.0.0.1:9000")
                .path_style(true),
        )
        .unwrap();
        assert_eq!(
            ps.url("docs/report.pdf").unwrap(),
            "http://127.0.0.1:9000/my-bucket/docs/report.pdf"
        );
    }

    #[test]
    fn s3_presign_generates_sigv4_query_params() {
        let driver = S3Driver::new(
            S3Config::new("assets", "us-east-1", "AKIAIOSFODNN7EXAMPLE", "secret")
                .endpoint("http://127.0.0.1:9000")
                .path_style(true),
        )
        .unwrap();
        let ts = chrono::DateTime::parse_from_rfc3339("2026-01-02T03:04:05Z")
            .unwrap()
            .with_timezone(&chrono::Utc);
        let url = driver.presign_url("GET", "a/b c.txt", 300, ts).unwrap();
        assert!(url.starts_with("http://127.0.0.1:9000/assets/a/b%20c.txt?"));
        assert!(url.contains("X-Amz-Algorithm=AWS4-HMAC-SHA256"));
        assert!(url.contains("X-Amz-Expires=300"));
        assert!(url.contains("X-Amz-SignedHeaders=host"));
        assert!(url.contains("&X-Amz-Signature="));
    }

    #[test]
    fn s3_parses_list_objects_v2_xml_with_entities() {
        let xml = r#"<ListBucketResult><Contents><Key>a/b&amp;c.txt</Key></Contents><Contents><Key>d/e.png</Key></Contents><NextContinuationToken>tok&amp;1</NextContinuationToken></ListBucketResult>"#;
        let (keys, next) = parse_list_objects_v2_xml(xml);
        assert_eq!(keys, vec!["a/b&c.txt", "d/e.png"]);
        assert_eq!(next.as_deref(), Some("tok&1"));
    }

    #[test]
    fn s3_validates_bucket_region_and_ipv6_loopback() {
        assert!(S3Driver::new(S3Config::new("bad/bucket", "us-east-1", "ak", "sk")).is_err());
        assert!(S3Driver::new(S3Config::new("bucket?x=1", "us-east-1", "ak", "sk")).is_err());
        assert!(S3Driver::new(S3Config::new("bucket#frag", "us-east-1", "ak", "sk")).is_err());
        assert!(S3Driver::new(S3Config::new("my bucket", "us-east-1", "ak", "sk")).is_err());
        assert!(S3Driver::new(S3Config::new("a..b", "us-east-1", "ak", "sk")).is_err());
        assert!(S3Driver::new(S3Config::new("ok-bucket", "us/../eu", "ak", "sk")).is_err());
        assert!(S3Driver::new(S3Config::new("ok-bucket", "us-east-1", "ak", "sk")).is_ok());

        assert!(is_loopback_host("[::1]:9000"));
        assert!(is_loopback_host("[::1]"));
        assert!(is_loopback_host("::1"));
        assert!(is_loopback_host("127.0.0.1:9000"));
        assert!(is_loopback_host("localhost:9000"));
        assert!(!is_loopback_host("s3.amazonaws.com"));
        assert!(!is_loopback_host("[2001:db8::1]:9000"));
    }
}
