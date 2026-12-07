//! Automated AES-256-GCM encrypted database backup & restore with retention (`syathir backup`).
//!
//! File format: `SYBK1` (5-byte magic) || 12-byte random nonce || AES-256-GCM ciphertext+tag.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use anyhow::{bail, Context, Result};
use sha2::{Digest, Sha256};

const BACKUP_MAGIC: &[u8; 5] = b"SYBK1";

fn derive_key(secret: &str) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(secret.as_bytes());
    let digest = hasher.finalize();
    let mut key = [0u8; 32];
    key.copy_from_slice(&digest);
    key
}

/// Encrypt raw backup bytes using AES-256-GCM with a fresh OS-random 96-bit nonce.
pub fn encrypt_backup_bytes(plaintext: &[u8], secret: &str) -> Result<Vec<u8>> {
    if secret.trim().len() < 16 {
        bail!("Backup encryption key must be at least 16 characters");
    }
    let key = derive_key(secret);
    let cipher = Aes256Gcm::new_from_slice(&key)
        .map_err(|_| anyhow::anyhow!("Failed to initialize AES-256-GCM cipher"))?;

    let mut nonce_bytes = [0u8; 12];
    getrandom::fill(&mut nonce_bytes)
        .map_err(|e| anyhow::anyhow!("OS CSPRNG failure generating backup nonce: {e}"))?;
    let nonce = Nonce::from_slice(&nonce_bytes);

    let ciphertext = cipher
        .encrypt(nonce, plaintext)
        .map_err(|_| anyhow::anyhow!("AES-256-GCM encryption failed"))?;

    let mut out = Vec::with_capacity(BACKUP_MAGIC.len() + 12 + ciphertext.len());
    out.extend_from_slice(BACKUP_MAGIC);
    out.extend_from_slice(&nonce_bytes);
    out.extend_from_slice(&ciphertext);
    Ok(out)
}

/// Decrypt an encrypted `.enc` backup file, verifying magic header and AEAD integrity tag.
pub fn decrypt_backup_bytes(payload: &[u8], secret: &str) -> Result<Vec<u8>> {
    if payload.len() < BACKUP_MAGIC.len() + 12 + 16 || &payload[..5] != BACKUP_MAGIC {
        bail!("Invalid or corrupted Syathir backup file (bad header)");
    }
    let key = derive_key(secret);
    let cipher = Aes256Gcm::new_from_slice(&key)
        .map_err(|_| anyhow::anyhow!("Failed to initialize AES-256-GCM cipher"))?;
    let nonce = Nonce::from_slice(&payload[5..17]);
    cipher
        .decrypt(nonce, &payload[17..])
        .map_err(|_| anyhow::anyhow!("Backup decryption failed (wrong key or tampered file)"))
}

fn resolve_key(project_root: &Path, explicit: Option<&str>) -> Result<String> {
    if let Some(k) = explicit {
        return Ok(k.to_string());
    }
    if let Ok(k) = std::env::var("APP_KEY") {
        if !k.trim().is_empty() {
            return Ok(k);
        }
    }
    let env_path = project_root.join(".env");
    if let Ok(content) = fs::read_to_string(&env_path) {
        for line in content.lines() {
            let trimmed = line.trim();
            if let Some(val) = trimmed.strip_prefix("APP_KEY=") {
                let clean = val.trim().trim_matches('"').trim_matches('\'');
                if !clean.is_empty() {
                    return Ok(clean.to_string());
                }
            }
        }
    }
    bail!("No backup encryption key found. Pass --key or set APP_KEY in .env")
}

fn resolve_database_url(project_root: &Path, explicit: Option<&str>) -> Result<String> {
    if let Some(u) = explicit {
        return Ok(u.to_string());
    }
    if let Ok(u) = std::env::var("DATABASE_URL") {
        if !u.trim().is_empty() {
            return Ok(u);
        }
    }
    let env_path = project_root.join(".env");
    if let Ok(content) = fs::read_to_string(&env_path) {
        for line in content.lines() {
            let trimmed = line.trim();
            if let Some(val) = trimmed.strip_prefix("DATABASE_URL=") {
                let clean = val.trim().trim_matches('"').trim_matches('\'');
                if !clean.is_empty() {
                    return Ok(clean.to_string());
                }
            }
        }
    }
    bail!("No DATABASE_URL found. Pass --database-url or set DATABASE_URL in .env")
}

fn capture_database_dump(project_root: &Path, database_url: &str) -> Result<(Vec<u8>, &'static str)> {
    if let Some(rest) = database_url.strip_prefix("sqlite:") {
        let raw_path = rest.split('?').next().unwrap_or(rest).trim_start_matches("//");
        if raw_path == ":memory:" || raw_path.is_empty() {
            bail!("Cannot back up an in-memory SQLite database");
        }
        let db_path = if Path::new(raw_path).is_absolute() {
            PathBuf::from(raw_path)
        } else {
            project_root.join(raw_path)
        };
        let bytes = fs::read(&db_path)
            .with_context(|| format!("Failed to read SQLite database at {}", db_path.display()))?;
        return Ok((bytes, "sqlite"));
    }

    if database_url.starts_with("postgres://") || database_url.starts_with("postgresql://") {
        // Extract password into `PGPASSWORD` env var so it is never visible in `ps aux` argv.
        let (sanitized_url, extracted_pw) = strip_pg_url_password(database_url);
        let mut cmd = Command::new("pg_dump");
        cmd.arg("--no-owner").arg("--no-acl").arg(&sanitized_url);
        if let Some(pw) = extracted_pw {
            cmd.env("PGPASSWORD", pw);
        }
        let output = cmd
            .output()
            .context("Failed to invoke `pg_dump` — ensure postgresql-client is installed")?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            bail!("pg_dump failed: {stderr}");
        }
        return Ok((output.stdout, "sql"));
    }

    bail!("Unsupported DATABASE_URL scheme for backup")
}

/// Percent-decode a URL component (e.g. `p%40ss` -> `p@ss`) for `PGPASSWORD`.
fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex_str) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(val) = u8::from_str_radix(hex_str, 16) {
                    out.push(val);
                    i += 3;
                    continue;
                }
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Remove embedded password from `postgres://user:pass@host/db?password=...` (both userinfo
/// and query string), percent-decoding it so it can be passed safely via `PGPASSWORD`.
fn strip_pg_url_password(url: &str) -> (String, Option<String>) {
    let Some(scheme_end) = url.find("://") else {
        return (url.to_string(), None);
    };
    let scheme = &url[..scheme_end];
    let rest = &url[scheme_end + 3..];
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    let tail = &rest[authority_end..];

    let mut extracted_pw: Option<String> = None;
    let clean_authority = if let Some(at_pos) = authority.rfind('@') {
        let userinfo = &authority[..at_pos];
        if let Some(colon_pos) = userinfo.find(':') {
            let user = &userinfo[..colon_pos];
            let raw_pass = &userinfo[colon_pos + 1..];
            extracted_pw = Some(percent_decode(raw_pass));
            format!("{user}@{}", &authority[at_pos + 1..])
        } else {
            authority.to_string()
        }
    } else {
        authority.to_string()
    };

    // Strip any `?password=...` or `&password=...` from query string as well.
    let clean_tail = if let Some(q_pos) = tail.find('?') {
        let path_part = &tail[..q_pos];
        let after_q = &tail[q_pos + 1..];
        let (query_part, frag_part) = match after_q.find('#') {
            Some(f_pos) => (&after_q[..f_pos], &after_q[f_pos..]),
            None => (after_q, ""),
        };
        let mut kept = Vec::new();
        for pair in query_part.split('&') {
            if pair.is_empty() {
                continue;
            }
            if let Some((k, v)) = pair.split_once('=') {
                if k.eq_ignore_ascii_case("password") {
                    if extracted_pw.is_none() {
                        extracted_pw = Some(percent_decode(v));
                    }
                    continue;
                }
            }
            kept.push(pair);
        }
        if kept.is_empty() {
            format!("{path_part}{frag_part}")
        } else {
            format!("{path_part}?{}{frag_part}", kept.join("&"))
        }
    } else {
        tail.to_string()
    };

    (format!("{scheme}://{clean_authority}{clean_tail}"), extracted_pw)
}

/// Prune oldest `*.enc` backups in `dir`, retaining at most `keep` newest files.
pub fn enforce_retention(dir: &Path, keep: usize) -> Result<usize> {
    if keep == 0 || !dir.exists() {
        return Ok(0);
    }
    let mut files: Vec<PathBuf> = fs::read_dir(dir)?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("enc"))
        .collect();
    files.sort();
    let mut removed = 0;
    while files.len() > keep {
        let oldest = files.remove(0);
        if fs::remove_file(&oldest).is_ok() {
            removed += 1;
        }
    }
    Ok(removed)
}

/// Run an encrypted backup and enforce retention.
pub fn run_backup(
    project_root: &Path,
    output_dir: &Path,
    keep: usize,
    key: Option<&str>,
    database_url: Option<&str>,
) -> Result<PathBuf> {
    let secret = resolve_key(project_root, key)?;
    let db_url = resolve_database_url(project_root, database_url)?;
    let (dump_bytes, ext) = capture_database_dump(project_root, &db_url)?;
    let encrypted = encrypt_backup_bytes(&dump_bytes, &secret)?;

    let target_dir = if output_dir.is_absolute() {
        output_dir.to_path_buf()
    } else {
        project_root.join(output_dir)
    };
    fs::create_dir_all(&target_dir)?;

    let ts = chrono::Utc::now().format("%Y%m%d_%H%M%S_%3f");
    let file_path = target_dir.join(format!("backup_{ts}.{ext}.enc"));
    fs::write(&file_path, &encrypted)?;

    let pruned = enforce_retention(&target_dir, keep)?;
    println!(
        "✓ Encrypted backup written to {} ({} bytes, pruned {} old backup(s))",
        file_path.display(),
        encrypted.len(),
        pruned
    );
    Ok(file_path)
}

/// Decrypt a `.enc` backup file to `output_path`.
pub fn run_restore(
    project_root: &Path,
    backup_file: &Path,
    output_path: &Path,
    key: Option<&str>,
) -> Result<PathBuf> {
    let secret = resolve_key(project_root, key)?;
    let src = if backup_file.is_absolute() {
        backup_file.to_path_buf()
    } else {
        project_root.join(backup_file)
    };
    let dest = if output_path.is_absolute() {
        output_path.to_path_buf()
    } else {
        project_root.join(output_path)
    };
    let encrypted = fs::read(&src)
        .with_context(|| format!("Failed to read backup file {}", src.display()))?;
    let decrypted = decrypt_backup_bytes(&encrypted, &secret)?;
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(&dest, &decrypted)?;
    println!(
        "✓ Restored decrypted backup to {} ({} bytes)",
        dest.display(),
        decrypted.len()
    );
    Ok(dest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backup_sqlite_encrypt_restore_and_retention_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let db_file = dir.path().join("app.sqlite");
        fs::write(&db_file, b"SQLite format 3\0test-payload-data").unwrap();
        let secret = "test-backup-secret-key-at-least-32-bytes";
        let db_url = format!("sqlite:{}", db_file.display());

        let b1 = run_backup(dir.path(), Path::new("backups"), 2, Some(secret), Some(&db_url)).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(5));
        let _b2 = run_backup(dir.path(), Path::new("backups"), 2, Some(secret), Some(&db_url)).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(5));
        let b3 = run_backup(dir.path(), Path::new("backups"), 2, Some(secret), Some(&db_url)).unwrap();

        // Retention keep=2 pruned the oldest backup (b1)
        assert!(!b1.exists());
        assert!(b3.exists());

        // Restore with right key recovers exact original bytes
        let restored = dir.path().join("restored.sqlite");
        run_restore(dir.path(), &b3, &restored, Some(secret)).unwrap();
        assert_eq!(fs::read(&restored).unwrap(), b"SQLite format 3\0test-payload-data");

        // Wrong key must fail AEAD verification
        assert!(run_restore(dir.path(), &b3, &restored, Some("wrong-secret-key-1234567890")).is_err());
    }
}
