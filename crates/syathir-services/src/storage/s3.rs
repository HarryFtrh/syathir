#[cfg(feature = "s3")]
use super::*;

#[derive(Clone)]
pub struct S3Config {
    pub bucket: String,
    pub region: String,
    pub endpoint: Option<String>,
    pub access_key: String,
    pub secret_key: String,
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
            path_style: false,
        }
    }

    pub fn endpoint(mut self, endpoint: impl Into<String>) -> Self {
        self.endpoint = Some(endpoint.into());
        self
    }

    pub fn path_style(mut self, enabled: bool) -> Self {
        self.path_style = enabled;
        self
    }
}

#[cfg(feature = "s3")]
pub struct S3Driver {
    bucket: Box<::s3::Bucket>,
}

#[cfg(feature = "s3")]
impl S3Driver {
    pub fn new(config: S3Config) -> Result<Self> {
        use ::s3::creds::Credentials;
        use ::s3::region::Region;
        use ::s3::Bucket;

        let creds = Credentials::new(
            Some(&config.access_key),
            Some(&config.secret_key),
            None,
            None,
            None,
        )
        .map_err(|e| SyathirError::Config(format!("Invalid S3 credentials: {e}")))?;

        let region = if let Some(endpoint) = config.endpoint {
            Region::Custom {
                region: config.region,
                endpoint,
            }
        } else {
            config
                .region
                .parse()
                .map_err(|e| SyathirError::Config(format!("Invalid S3 region: {e}")))?
        };

        let mut bucket = Bucket::new(&config.bucket, region, creds)
            .map_err(|e| SyathirError::Config(format!("Failed to configure S3 bucket: {e}")))?;

        if config.path_style {
            bucket.set_path_style();
        }

        Ok(Self { bucket })
    }
}

#[cfg(feature = "s3")]
#[async_trait]
impl Driver for S3Driver {
    fn url(&self, path: &str) -> Result<String> {
        let clean = validate_relative_path(path)?;
        Ok(format!("{}/{}", self.bucket.url().trim_end_matches('/'), clean))
    }

    async fn temporary_url(&self, path: &str, expires_in: std::time::Duration) -> Result<String> {
        let clean = validate_relative_path(path)?;
        let secs = expires_in.as_secs().clamp(1, 604_800) as u32;
        self.bucket
            .presign_get(clean, secs, None)
            .await
            .map_err(|e| SyathirError::Internal(format!("S3 presign error on '{clean}': {e}")))
    }

    async fn temporary_upload_url(&self, path: &str, expires_in: std::time::Duration) -> Result<String> {
        let clean = validate_relative_path(path)?;
        let secs = expires_in.as_secs().clamp(1, 604_800) as u32;
        self.bucket
            .presign_put(clean, secs, None, None)
            .await
            .map_err(|e| SyathirError::Internal(format!("S3 presign_put error on '{clean}': {e}")))
    }

    async fn put(&self, path: &str, bytes: &[u8]) -> Result<()> {
        let clean = validate_relative_path(path)?;
        let resp = self
            .bucket
            .put_object(clean, bytes)
            .await
            .map_err(|e| SyathirError::Internal(format!("S3 put error on '{clean}': {e}")))?;
        if !(200..=299).contains(&resp.status_code()) {
            return Err(SyathirError::Internal(format!(
                "S3 put_object unexpected status {} on '{clean}'",
                resp.status_code()
            )));
        }
        Ok(())
    }

    async fn get(&self, path: &str) -> Result<Vec<u8>> {
        let clean = validate_relative_path(path)?;
        let response = self.bucket.get_object(clean).await.map_err(|e| {
            let msg = e.to_string();
            if msg.contains("404") || msg.contains("NoSuchKey") {
                SyathirError::NotFound(format!("S3 object not found '{clean}': {e}"))
            } else {
                SyathirError::Internal(format!("S3 get_object error on '{clean}': {e}"))
            }
        })?;
        match response.status_code() {
            200..=299 => Ok(response.into_bytes().to_vec()),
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
        let resp = self
            .bucket
            .delete_object(clean)
            .await
            .map_err(|e| SyathirError::Internal(format!("S3 delete error on '{clean}': {e}")))?;
        if !(200..=299).contains(&resp.status_code()) && resp.status_code() != 404 {
            return Err(SyathirError::Internal(format!(
                "S3 delete_object unexpected status {} on '{clean}'",
                resp.status_code()
            )));
        }
        Ok(())
    }

    async fn size(&self, path: &str) -> Result<u64> {
        let clean = validate_relative_path(path)?;
        match self.bucket.head_object(clean).await {
            Ok((meta, 200..=299)) => Ok(meta.content_length.map(|l| l.max(0) as u64).unwrap_or(0)),
            Ok((_, 404)) => Err(SyathirError::NotFound(format!("S3 object not found '{clean}'"))),
            Ok((_, status)) => Err(SyathirError::Internal(format!(
                "S3 head_object unexpected status {status} on '{clean}'"
            ))),
            Err(e) => Err(SyathirError::Internal(format!(
                "S3 head_object error on '{clean}': {e}"
            ))),
        }
    }

    async fn exists(&self, path: &str) -> Result<bool> {
        let clean = validate_relative_path(path)?;
        match self.bucket.head_object(clean).await {
            Ok((_, 200..=299)) => Ok(true),
            Ok((_, 404)) => Ok(false),
            Ok((_, status)) => Err(SyathirError::Internal(format!(
                "S3 head_object unexpected status {status} on '{clean}'"
            ))),
            Err(e) => Err(SyathirError::Internal(format!(
                "S3 head_object error on '{clean}': {e}"
            ))),
        }
    }

    async fn put_stream(
        &self,
        path: &str,
        mut reader: Box<dyn tokio::io::AsyncRead + Unpin + Send>,
    ) -> Result<()> {
        let clean = validate_relative_path(path)?;
        let status = self
            .bucket
            .put_object_stream(&mut reader, clean)
            .await
            .map_err(|e| SyathirError::Internal(format!("S3 put_stream error on '{clean}': {e}")))?;
        if !(200..300).contains(&status.status_code()) {
            return Err(SyathirError::Internal(format!(
                "S3 put_stream unexpected HTTP {} on '{clean}'",
                status.status_code()
            )));
        }
        Ok(())
    }

    async fn get_stream(
        &self,
        path: &str,
    ) -> Result<Box<dyn tokio::io::AsyncRead + Unpin + Send>> {
        let clean = validate_relative_path(path)?;
        let response = self
            .bucket
            .get_object_stream(clean)
            .await
            .map_err(|e| {
                let msg = e.to_string();
                if msg.contains("404") || msg.contains("NoSuchKey") {
                    SyathirError::NotFound(format!("S3 object not found '{clean}': {e}"))
                } else {
                    SyathirError::Internal(format!("S3 get_object_stream error on '{clean}': {e}"))
                }
            })?;

        match response.status_code {
            200..=299 => {
                let reader = S3StreamReader {
                    stream: response,
                    buffer: bytes::Bytes::new(),
                };
                Ok(Box::new(reader))
            }
            404 => Err(SyathirError::NotFound(format!("S3 object not found '{clean}'"))),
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
        let pages = self
            .bucket
            .list(clean, None)
            .await
            .map_err(|e| SyathirError::Internal(format!("S3 list error: {e}")))?;
        let mut keys = Vec::new();
        for page in pages {
            for item in page.contents {
                keys.push(item.key);
            }
        }
        Ok(keys)
    }
}

#[cfg(feature = "s3")]
struct S3StreamReader {
    stream: ::s3::request::ResponseDataStream,
    buffer: bytes::Bytes,
}

#[cfg(feature = "s3")]
impl tokio::io::AsyncRead for S3StreamReader {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        use tokio_stream::Stream;
        loop {
            if !self.buffer.is_empty() {
                let to_read = self.buffer.len().min(buf.remaining());
                buf.put_slice(&self.buffer[..to_read]);
                self.buffer = self.buffer.slice(to_read..);
                return std::task::Poll::Ready(Ok(()));
            }

            match std::pin::Pin::new(&mut self.stream).poll_next(cx) {
                std::task::Poll::Ready(Some(Ok(chunk))) => {
                    self.buffer = chunk;
                }
                std::task::Poll::Ready(Some(Err(err))) => {
                    return std::task::Poll::Ready(Err(std::io::Error::other(err.to_string())));
                }
                std::task::Poll::Ready(None) => {
                    return std::task::Poll::Ready(Ok(()));
                }
                std::task::Poll::Pending => return std::task::Poll::Pending,
            }
        }
    }
}

