use syathir_core::{Result, SyathirError};

use super::{S3Config, S3Driver};

pub(super) fn validate_s3_identifier(value: &str, label: &str) -> Result<String> {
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

pub(super) fn resolve_s3_endpoint(config: &S3Config) -> Result<(String, String, String)> {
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
        if config.path_style || is_ip_host(host_part) {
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

pub(super) fn strip_host_port(host: &str) -> &str {
    if let Some(rest) = host.strip_prefix('[') {
        rest.split_once(']').map_or(rest, |(ip, _)| ip)
    } else if host.matches(':').count() == 1 {
        host.split(':').next().unwrap_or(host)
    } else {
        host
    }
}

fn is_ip_host(host: &str) -> bool {
    strip_host_port(host).parse::<std::net::IpAddr>().is_ok()
}

pub(super) fn is_loopback_host(host: &str) -> bool {
    matches!(strip_host_port(host), "127.0.0.1" | "localhost" | "::1")
}

pub(super) fn sha256_hex(data: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    hex::encode(Sha256::digest(data))
}

fn hmac_sha256(key: &[u8], data: &[u8]) -> Result<Vec<u8>> {
    Ok(syathir_core::crypto::hmac_sha256(key, data).to_vec())
}

fn derive_signing_key(secret: &str, date_stamp: &str, region: &str) -> Result<Vec<u8>> {
    let k_date = hmac_sha256(format!("AWS4{secret}").as_bytes(), date_stamp.as_bytes())?;
    let k_region = hmac_sha256(&k_date, region.as_bytes())?;
    let k_service = hmac_sha256(&k_region, b"s3")?;
    hmac_sha256(&k_service, b"aws4_request")
}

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

impl S3Driver {
    pub(super) fn canonical_object_uri(&self, clean_key: &str) -> String {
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

    pub(super) fn active_session_token(&self) -> Option<&str> {
        self.config
            .session_token
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
    }

    pub(super) fn apply_auth_headers(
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

    pub(super) fn sign_request(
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

        let host_lower = self.host.to_ascii_lowercase();
        let (canonical_headers, signed_headers) = if let Some(token) = self.active_session_token() {
            (
                format!(
                    "host:{host_lower}\nx-amz-content-sha256:{payload_hash}\nx-amz-date:{amz_date}\nx-amz-security-token:{token}\n"
                ),
                "host;x-amz-content-sha256;x-amz-date;x-amz-security-token",
            )
        } else {
            (
                format!(
                    "host:{host_lower}\nx-amz-content-sha256:{payload_hash}\nx-amz-date:{amz_date}\n"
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

    pub(super) fn presign_url(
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
        let canonical_headers = format!("host:{}\n", self.host.to_ascii_lowercase());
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
