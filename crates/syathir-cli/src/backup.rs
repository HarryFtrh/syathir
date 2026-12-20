use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use anyhow::{bail, Context, Result};
use sha2::{Digest, Sha256};

const BACKUP_MAGIC: &[u8; 5] = b"SYBK1";

fn derive_key(secret: &str) -> [u8; 32] {
    syathir_core::derive_domain_key(secret, syathir_core::KeyDomain::Storage)
}

fn derive_legacy_sha256_key(secret: &str) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(secret.as_bytes());
    let digest = hasher.finalize();
    let mut key = [0u8; 32];
    key.copy_from_slice(&digest);
    key
}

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
    let nonce = Nonce::from(nonce_bytes);

    let ciphertext = cipher
        .encrypt(&nonce, plaintext)
        .map_err(|_| anyhow::anyhow!("AES-256-GCM encryption failed"))?;

    let mut out = Vec::with_capacity(BACKUP_MAGIC.len() + 12 + ciphertext.len());
    out.extend_from_slice(BACKUP_MAGIC);
    out.extend_from_slice(&nonce_bytes);
    out.extend_from_slice(&ciphertext);
    Ok(out)
}

pub fn decrypt_backup_bytes(payload: &[u8], secret: &str) -> Result<Vec<u8>> {
    if payload.len() < BACKUP_MAGIC.len() + 12 + 16 || &payload[..5] != BACKUP_MAGIC {
        bail!("Invalid or corrupted Syathir backup file (bad header)");
    }
    let key = derive_key(secret);
    let cipher = Aes256Gcm::new_from_slice(&key)
        .map_err(|_| anyhow::anyhow!("Failed to initialize AES-256-GCM cipher"))?;
    let nonce = Nonce::try_from(&payload[5..17])
        .map_err(|_| anyhow::anyhow!("Invalid backup nonce"))?;
    if let Ok(plain) = cipher.decrypt(&nonce, &payload[17..]) {
        return Ok(plain);
    }
    let legacy_key = derive_legacy_sha256_key(secret);
    let legacy_cipher = Aes256Gcm::new_from_slice(&legacy_key)
        .map_err(|_| anyhow::anyhow!("Failed to initialize legacy AES-256-GCM cipher"))?;
    legacy_cipher
        .decrypt(&nonce, &payload[17..])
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
        let wal_path = PathBuf::from(format!("{}-wal", db_path.display()));
        let has_wal = wal_path.exists()
            && fs::metadata(&wal_path).map(|m| m.len() > 0).unwrap_or(false);

        let mut rand_bytes = [0u8; 16];
        getrandom::fill(&mut rand_bytes)
            .map_err(|e| anyhow::anyhow!("OS CSPRNG failure generating backup dir name: {e}"))?;
        let rand_suffix: String = rand_bytes.iter().map(|b| format!("{b:02x}")).collect();
        let snap_dir = std::env::temp_dir().join(format!(
            "syathir_backup_{}_{}",
            std::process::id(),
            rand_suffix
        ));
        fs::create_dir_all(&snap_dir)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&snap_dir, fs::Permissions::from_mode(0o700));
        }
        let snapshot = snap_dir.join("snapshot.sqlite");
        let cmd_res = Command::new("sqlite3")
            .arg("--")
            .arg(&db_path)
            .arg(format!(".backup '{}'", snapshot.display().to_string().replace('\'', "''")))
            .output();
        if let Ok(out) = cmd_res {
            if out.status.success() && snapshot.exists() {
                let bytes = fs::read(&snapshot);
                let _ = fs::remove_dir_all(&snap_dir);
                return Ok((bytes?, "sqlite"));
            }
        }
        let _ = fs::remove_dir_all(&snap_dir);
        if has_wal {
            bail!(
                "SQLite WAL file `{}` has uncheckpointed data and `sqlite3` CLI is unavailable to perform `.backup` safely",
                wal_path.display()
            );
        }
        let bytes = fs::read(&db_path)
            .with_context(|| format!("Failed to read SQLite database at {}", db_path.display()))?;
        return Ok((bytes, "sqlite"));
    }

    if database_url.starts_with("postgres://") || database_url.starts_with("postgresql://") {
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

    if let Some(rest) = database_url
        .strip_prefix("mysql://")
        .or_else(|| database_url.strip_prefix("mariadb://"))
    {
        let parsed = parse_mysql_url(rest)?;
        let mut cmd = Command::new("mysqldump");
        cmd.arg("--single-transaction")
            .arg("--quick")
            .arg("-h")
            .arg(&parsed.host)
            .arg("-P")
            .arg(parsed.port.to_string());
        if let Some(u) = parsed.user {
            cmd.arg("-u").arg(u);
        }
        if let Some(p) = parsed.password {
            cmd.env("MYSQL_PWD", p);
        }
        if parsed.database.starts_with('-') {
            bail!("Invalid MySQL database name starting with '-'");
        }
        cmd.arg("--").arg(&parsed.database);
        let output = cmd
            .output()
            .context("Failed to invoke `mysqldump` — ensure mysql-client is installed")?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            bail!("mysqldump failed: {stderr}");
        }
        return Ok((output.stdout, "sql"));
    }

    bail!("Unsupported DATABASE_URL scheme for backup")
}

struct MysqlConnectionParams {
    host: String,
    port: u16,
    user: Option<String>,
    password: Option<String>,
    database: String,
}

fn parse_mysql_url(rest: &str) -> Result<MysqlConnectionParams> {
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    let tail = &rest[authority_end..];
    let db_path = tail.split(['?', '#']).next().unwrap_or("").trim_start_matches('/');
    if db_path.is_empty() {
        bail!("Missing database name in MySQL DATABASE_URL");
    }

    let (userinfo, hostport) = match authority.rfind('@') {
        Some(pos) => (Some(&authority[..pos]), &authority[pos + 1..]),
        None => (None, authority),
    };
    let (user, password) = match userinfo {
        Some(u) => match u.split_once(':') {
            Some((usr, pass)) => (Some(percent_decode(usr)), Some(percent_decode(pass))),
            None => (Some(percent_decode(u)), None),
        },
        None => (None, None),
    };
    let (host, port) = if let Some((h, p)) = hostport.rsplit_once(':') {
        (h.to_string(), p.parse::<u16>().unwrap_or(3306))
    } else {
        (
            if hostport.is_empty() { "127.0.0.1" } else { hostport }.to_string(),
            3306,
        )
    };
    Ok(MysqlConnectionParams {
        host,
        port,
        user,
        password,
        database: db_path.to_string(),
    })
}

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

fn write_private_file(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    let mut opts = fs::OpenOptions::new();
    opts.create(true).write(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts
        .open(path)
        .with_context(|| format!("Failed to open private file {}", path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))
            .with_context(|| format!("Failed to enforce 0600 permissions on {}", path.display()))?;
    }
    file.write_all(bytes)
        .with_context(|| format!("Failed to write private file {}", path.display()))?;
    Ok(())
}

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
    write_private_file(&file_path, &encrypted)?;

    let pruned = enforce_retention(&target_dir, keep)?;
    println!(
        "✓ Encrypted backup written to {} ({} bytes, pruned {} old backup(s))",
        file_path.display(),
        encrypted.len(),
        pruned
    );
    Ok(file_path)
}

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
    write_private_file(&dest, &decrypted)?;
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

        assert!(!b1.exists());
        assert!(b3.exists());

        let restored = dir.path().join("restored.sqlite");
        run_restore(dir.path(), &b3, &restored, Some(secret)).unwrap();
        assert_eq!(fs::read(&restored).unwrap(), b"SQLite format 3\0test-payload-data");

        assert!(run_restore(dir.path(), &b3, &restored, Some("wrong-secret-key-1234567890")).is_err());
    }

    #[test]
    fn backup_decrypt_supports_hkdf_and_legacy_sha256_fallback() {
        let secret = "test-backup-secret-key-at-least-32-bytes";
        let plain = b"important-pg-dump-sql";
        let hkdf_ct = encrypt_backup_bytes(plain, secret).unwrap();
        assert_eq!(decrypt_backup_bytes(&hkdf_ct, secret).unwrap(), plain);

        let legacy_key = derive_legacy_sha256_key(secret);
        let cipher = Aes256Gcm::new_from_slice(&legacy_key).unwrap();
        let nonce_bytes = [9u8; 12];
        let legacy_body = cipher.encrypt(&Nonce::try_from(nonce_bytes.as_slice()).unwrap(), plain.as_ref()).unwrap();
        let mut legacy_payload = Vec::new();
        legacy_payload.extend_from_slice(BACKUP_MAGIC);
        legacy_payload.extend_from_slice(&nonce_bytes);
        legacy_payload.extend_from_slice(&legacy_body);
        assert_eq!(decrypt_backup_bytes(&legacy_payload, secret).unwrap(), plain);
    }
}
