use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use anyhow::{bail, Context, Result};
use sha2::{Digest, Sha256};
use zeroize::{Zeroize, Zeroizing};

const BACKUP_LEGACY_MAGIC: &[u8; 5] = b"SYBK1";
const BACKUP_V2_MAGIC: &[u8; 5] = b"SYBK2";
const BACKUP_V2_HEADER_LEN: usize = 5 + 16 + 12;

fn derive_v2_key(secret: &str, salt: &[u8; 16]) -> Result<Zeroizing<[u8; 32]>> {
    let mut out = Zeroizing::new([0u8; 32]);
    argon2::Argon2::default()
        .hash_password_into(secret.trim().as_bytes(), salt, &mut *out)
        .map_err(|e| anyhow::anyhow!("Argon2id backup key derivation failed: {e}"))?;
    Ok(out)
}

fn derive_key(secret: &str) -> Zeroizing<[u8; 32]> {
    Zeroizing::new(syathir_core::derive_domain_key(
        secret,
        syathir_core::KeyDomain::Storage,
    ))
}

fn derive_legacy_sha256_key(secret: &str) -> Zeroizing<[u8; 32]> {
    let mut hasher = Sha256::new();
    hasher.update(secret.as_bytes());
    let digest = hasher.finalize();
    let mut key = Zeroizing::new([0u8; 32]);
    key.copy_from_slice(&digest);
    key
}

pub fn encrypt_backup_bytes(plaintext: &[u8], secret: &str) -> Result<Vec<u8>> {
    if secret.trim().len() < 16 {
        bail!("Backup encryption key must be at least 16 characters");
    }
    let mut salt = [0u8; 16];
    getrandom::fill(&mut salt)
        .map_err(|e| anyhow::anyhow!("OS CSPRNG failure generating backup salt: {e}"))?;
    let key = derive_v2_key(secret, &salt)?;
    let cipher = Aes256Gcm::new_from_slice(&*key)
        .map_err(|_| anyhow::anyhow!("Failed to initialize AES-256-GCM cipher"))?;

    let mut nonce_bytes = [0u8; 12];
    getrandom::fill(&mut nonce_bytes)
        .map_err(|e| anyhow::anyhow!("OS CSPRNG failure generating backup nonce: {e}"))?;
    let nonce = Nonce::from(nonce_bytes);

    let mut header = [0u8; BACKUP_V2_HEADER_LEN];
    header[..5].copy_from_slice(BACKUP_V2_MAGIC);
    header[5..21].copy_from_slice(&salt);
    header[21..33].copy_from_slice(&nonce_bytes);

    let ciphertext = cipher
        .encrypt(
            &nonce,
            Payload {
                msg: plaintext,
                aad: &header,
            },
        )
        .map_err(|_| anyhow::anyhow!("AES-256-GCM encryption failed"))?;

    let mut out = Vec::with_capacity(BACKUP_V2_HEADER_LEN + ciphertext.len());
    out.extend_from_slice(&header);
    out.extend_from_slice(&ciphertext);
    Ok(out)
}

pub fn decrypt_backup_bytes(payload: &[u8], secret: &str) -> Result<Vec<u8>> {
    if payload.len() >= BACKUP_V2_HEADER_LEN + 16 && &payload[..5] == BACKUP_V2_MAGIC {
        let mut salt = [0u8; 16];
        salt.copy_from_slice(&payload[5..21]);
        let key = derive_v2_key(secret, &salt)?;
        let cipher = Aes256Gcm::new_from_slice(&*key)
            .map_err(|_| anyhow::anyhow!("Failed to initialize AES-256-GCM cipher"))?;
        let nonce = Nonce::try_from(&payload[21..33])
            .map_err(|_| anyhow::anyhow!("Invalid backup nonce"))?;
        return cipher
            .decrypt(
                &nonce,
                Payload {
                    msg: &payload[BACKUP_V2_HEADER_LEN..],
                    aad: &payload[..BACKUP_V2_HEADER_LEN],
                },
            )
            .map_err(|_| anyhow::anyhow!("Backup decryption failed (wrong key or tampered file)"));
    }

    if payload.len() < BACKUP_LEGACY_MAGIC.len() + 12 + 16 || &payload[..5] != BACKUP_LEGACY_MAGIC {
        bail!("Invalid or corrupted Syathir backup file (bad header)");
    }
    let key = derive_key(secret);
    let cipher = Aes256Gcm::new_from_slice(&*key)
        .map_err(|_| anyhow::anyhow!("Failed to initialize AES-256-GCM cipher"))?;
    let nonce =
        Nonce::try_from(&payload[5..17]).map_err(|_| anyhow::anyhow!("Invalid backup nonce"))?;
    if let Ok(plain) = cipher.decrypt(&nonce, &payload[17..]) {
        return Ok(plain);
    }
    let legacy_key = derive_legacy_sha256_key(secret);
    let legacy_cipher = Aes256Gcm::new_from_slice(&*legacy_key)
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

const DEFAULT_BACKUP_MAX_BYTES: u64 = 512 * 1024 * 1024;

fn max_backup_bytes() -> u64 {
    std::env::var("SYATHIR_BACKUP_MAX_BYTES")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|&n| n > 0)
        .unwrap_or(DEFAULT_BACKUP_MAX_BYTES)
}

fn read_file_bounded(path: &Path, label: &str) -> Result<Vec<u8>> {
    use std::io::Read;
    let limit = max_backup_bytes();
    let meta = fs::metadata(path)
        .with_context(|| format!("Failed to stat {label} at {}", path.display()))?;
    if meta.len() > limit {
        bail!(
            "{label} at {} ({} bytes) exceeds maximum in-memory backup limit ({limit} bytes; override via SYATHIR_BACKUP_MAX_BYTES)",
            path.display(),
            meta.len()
        );
    }
    let file = fs::File::open(path)
        .with_context(|| format!("Failed to open {label} at {}", path.display()))?;
    let mut buf = Vec::with_capacity(
        usize::try_from(meta.len())
            .unwrap_or(0)
            .min(16 * 1024 * 1024),
    );
    file.take(limit.saturating_add(1))
        .read_to_end(&mut buf)
        .with_context(|| format!("Failed to read {label} at {}", path.display()))?;
    if (buf.len() as u64) > limit {
        bail!(
            "{label} at {} grew beyond maximum in-memory backup limit ({limit} bytes)",
            path.display()
        );
    }
    Ok(buf)
}

fn run_dump_command_bounded(mut cmd: Command, tool: &str) -> Result<Vec<u8>> {
    use std::io::Read;
    const MAX_STDERR_BYTES: u64 = 64 * 1024;
    let limit = max_backup_bytes();
    let mut child = cmd
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .with_context(|| format!("Failed to invoke `{tool}`"))?;
    let mut stdout = child
        .stdout
        .take()
        .ok_or_else(|| anyhow::anyhow!("Failed to capture `{tool}` stdout"))?;
    let stderr_handle = child.stderr.take().map(|mut stderr_pipe| {
        std::thread::spawn(move || {
            let mut err_buf = Vec::new();
            let _ = stderr_pipe
                .by_ref()
                .take(MAX_STDERR_BYTES)
                .read_to_end(&mut err_buf);
            // Drain any remaining stderr bytes so the child never blocks on a full pipe.
            let _ = std::io::copy(&mut stderr_pipe, &mut std::io::sink());
            err_buf
        })
    });
    let mut buf = Vec::new();
    stdout
        .by_ref()
        .take(limit.saturating_add(1))
        .read_to_end(&mut buf)
        .with_context(|| format!("Failed reading `{tool}` output"))?;
    if (buf.len() as u64) > limit {
        let _ = child.kill();
        let _ = child.wait();
        if let Some(h) = stderr_handle {
            let _ = h.join();
        }
        bail!(
            "`{tool}` output exceeded maximum in-memory backup limit ({limit} bytes; override via SYATHIR_BACKUP_MAX_BYTES)"
        );
    }
    let status = child
        .wait()
        .with_context(|| format!("Failed waiting for `{tool}`"))?;
    let stderr_bytes = stderr_handle
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    if !status.success() {
        let stderr = String::from_utf8_lossy(&stderr_bytes);
        bail!("{tool} failed: {stderr}");
    }
    Ok(buf)
}

fn capture_database_dump(
    project_root: &Path,
    database_url: &str,
) -> Result<(Vec<u8>, &'static str)> {
    if let Some(rest) = database_url.strip_prefix("sqlite:") {
        let raw_path = rest
            .split('?')
            .next()
            .unwrap_or(rest)
            .trim_start_matches("//");
        if raw_path == ":memory:" || raw_path.is_empty() {
            bail!("Cannot back up an in-memory SQLite database");
        }
        let db_path = if Path::new(raw_path).is_absolute() {
            PathBuf::from(raw_path)
        } else {
            project_root.join(raw_path)
        };
        let wal_path = PathBuf::from(format!("{}-wal", db_path.display()));
        let has_wal = wal_path.exists() && fs::metadata(&wal_path).is_ok_and(|m| m.len() > 0);

        let mut rand_bytes = [0u8; 16];
        getrandom::fill(&mut rand_bytes)
            .map_err(|e| anyhow::anyhow!("OS CSPRNG failure generating backup dir name: {e}"))?;
        let rand_suffix: String = rand_bytes.iter().map(|b| format!("{b:02x}")).collect();
        let snap_dir = std::env::temp_dir().join(format!(
            "syathir_backup_{}_{}",
            std::process::id(),
            rand_suffix
        ));
        let mut dir_builder = fs::DirBuilder::new();
        dir_builder.recursive(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            dir_builder.mode(0o700);
        }
        dir_builder.create(&snap_dir).with_context(|| {
            format!(
                "Failed to create temporary backup directory at {}",
                snap_dir.display()
            )
        })?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&snap_dir, fs::Permissions::from_mode(0o700)).with_context(
                || {
                    format!(
                        "Failed to set 0700 permissions on temporary backup directory {}",
                        snap_dir.display()
                    )
                },
            )?;
        }
        let snapshot = snap_dir.join("snapshot.sqlite");
        let snapshot_str = snapshot.display().to_string();
        if snapshot_str
            .chars()
            .any(|c| c.is_control() || matches!(c, '\'' | '"' | '\\'))
        {
            let _ = fs::remove_dir_all(&snap_dir);
            bail!(
                "Refusing to run sqlite3 .backup with control or quote characters in temporary directory path"
            );
        }
        let cmd_res = Command::new("sqlite3")
            .arg("--")
            .arg(&db_path)
            .arg(format!(".backup '{snapshot_str}'"))
            .output();
        match cmd_res {
            Ok(out) if out.status.success() && snapshot.exists() => {
                let bytes = read_file_bounded(&snapshot, "SQLite backup snapshot");
                let _ = fs::remove_dir_all(&snap_dir);
                return Ok((bytes?, "sqlite"));
            }
            Ok(out) => {
                let _ = fs::remove_dir_all(&snap_dir);
                let stderr = String::from_utf8_lossy(&out.stderr);
                bail!("sqlite3 .backup failed: {stderr}");
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let _ = fs::remove_dir_all(&snap_dir);
            }
            Err(e) => {
                let _ = fs::remove_dir_all(&snap_dir);
                return Err(e).context("Failed to execute `sqlite3` for online backup");
            }
        }
        if has_wal {
            bail!(
                "SQLite WAL file `{}` has uncheckpointed data and `sqlite3` CLI is unavailable to perform `.backup` safely",
                wal_path.display()
            );
        }
        let bytes = read_file_bounded(&db_path, "SQLite database")?;
        return Ok((bytes, "sqlite"));
    }

    if database_url.starts_with("postgres://") || database_url.starts_with("postgresql://") {
        let (sanitized_url, extracted_pw) = strip_pg_url_password(database_url);
        let mut cmd = Command::new("pg_dump");
        cmd.arg("--no-owner").arg("--no-acl").arg(&sanitized_url);
        if let Some(mut pw) = extracted_pw {
            cmd.env("PGPASSWORD", &pw);
            pw.zeroize();
        }
        let bytes = run_dump_command_bounded(cmd, "pg_dump")?;
        return Ok((bytes, "sql"));
    }

    if let Some(rest) = database_url
        .strip_prefix("mysql://")
        .or_else(|| database_url.strip_prefix("mariadb://"))
    {
        let parsed = parse_mysql_url(rest)?;
        let mut cmd = Command::new("mysqldump");
        cmd.arg("--single-transaction")
            .arg("--quick")
            .arg(format!("--host={}", parsed.host))
            .arg(format!("--port={}", parsed.port));
        if let Some(u) = parsed.user {
            cmd.arg(format!("--user={u}"));
        }
        if let Some(mut p) = parsed.password {
            cmd.env("MYSQL_PWD", &p);
            p.zeroize();
        }
        if parsed.database.starts_with('-') {
            bail!("Invalid MySQL database name starting with '-'");
        }
        cmd.arg("--").arg(&parsed.database);
        let bytes = run_dump_command_bounded(cmd, "mysqldump")?;
        return Ok((bytes, "sql"));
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
    let db_path = tail
        .split(['?', '#'])
        .next()
        .unwrap_or("")
        .trim_start_matches('/');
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
    let (host, port) = if let Some(after_open) = hostport.strip_prefix('[') {
        let Some(close_idx) = after_open.find(']') else {
            bail!("Invalid IPv6 host in MySQL DATABASE_URL");
        };
        let ipv6_host = &after_open[..close_idx];
        let remainder = &after_open[close_idx + 1..];
        let port = if let Some(p_str) = remainder.strip_prefix(':') {
            p_str
                .parse::<u16>()
                .with_context(|| format!("Invalid port in MySQL DATABASE_URL: `{p_str}`"))?
        } else if remainder.is_empty() {
            3306
        } else {
            bail!("Invalid host/port in MySQL DATABASE_URL: `{hostport}`");
        };
        (ipv6_host.to_string(), port)
    } else if let Some((h, p)) = hostport.rsplit_once(':') {
        let port = p
            .parse::<u16>()
            .with_context(|| format!("Invalid port in MySQL DATABASE_URL: `{p}`"))?;
        (if h.is_empty() { "127.0.0.1" } else { h }.to_string(), port)
    } else {
        (
            if hostport.is_empty() {
                "127.0.0.1"
            } else {
                hostport
            }
            .to_string(),
            3306,
        )
    };
    if host.starts_with('-') || host.chars().any(char::is_control) {
        bail!("Invalid MySQL host in DATABASE_URL");
    }
    if let Some(ref u) = user {
        if u.starts_with('-') || u.chars().any(char::is_control) {
            bail!("Invalid MySQL username in DATABASE_URL");
        }
    }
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

    (
        format!("{scheme}://{clean_authority}{clean_tail}"),
        extracted_pw,
    )
}

pub fn enforce_retention(dir: &Path, keep: usize) -> Result<usize> {
    if keep == 0 || !dir.exists() {
        return Ok(0);
    }
    let mut files: Vec<PathBuf> = fs::read_dir(dir)?
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("backup_") && n.ends_with(".enc"))
        })
        .collect();
    files.sort();
    let mut removed = 0;
    let excess = files.len().saturating_sub(keep);
    for oldest in &files[..excess] {
        match fs::remove_file(oldest) {
            Ok(()) => removed += 1,
            Err(e) => eprintln!(
                "warning: failed to remove old backup {}: {e}",
                oldest.display()
            ),
        }
    }
    Ok(removed)
}

pub fn run_backup(
    project_root: &Path,
    output_dir: &Path,
    keep: usize,
    key: Option<&str>,
    database_url: Option<&str>,
) -> Result<PathBuf> {
    let secret = Zeroizing::new(resolve_key(project_root, key)?);
    let db_url = resolve_database_url(project_root, database_url)?;
    let (mut dump_bytes, ext) = capture_database_dump(project_root, &db_url)?;
    let enc_res = encrypt_backup_bytes(&dump_bytes, &secret);
    dump_bytes.zeroize();
    let encrypted = enc_res?;

    let target_dir = if output_dir.is_absolute() {
        output_dir.to_path_buf()
    } else {
        project_root.join(output_dir)
    };
    fs::create_dir_all(&target_dir)?;

    let ts = chrono::Utc::now().format("%Y%m%d_%H%M%S_%3f");
    let file_path = target_dir.join(format!("backup_{ts}.{ext}.enc"));
    crate::env_crypto::write_private_file(&file_path, &encrypted)?;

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
    let secret = Zeroizing::new(resolve_key(project_root, key)?);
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
    let encrypted = read_file_bounded(&src, "backup file")?;
    let mut decrypted = decrypt_backup_bytes(&encrypted, &secret)?;
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)?;
    }
    let dec_len = decrypted.len();
    let write_res = crate::env_crypto::write_private_file(&dest, &decrypted);
    decrypted.zeroize();
    write_res?;
    println!(
        "✓ Restored decrypted backup to {} ({} bytes)",
        dest.display(),
        dec_len
    );
    Ok(dest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backup_sqlite_encrypt_restore_and_retention_roundtrip() {
        use syathir_orm::{params, Db, RowExt, SqlExt};

        let dir = tempfile::tempdir().unwrap();
        let db_file = dir.path().join("app.sqlite");
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let create_url = format!("sqlite:{}?mode=rwc", db_file.display());
            let db = Db::connect(&create_url).await.unwrap();
            db.exec(
                "CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT NOT NULL)",
                params![],
            )
            .await
            .unwrap();
            db.exec(
                "INSERT INTO items (id, name) VALUES (1, 'syathir-backup-ok')",
                params![],
            )
            .await
            .unwrap();
            db.exec("PRAGMA wal_checkpoint(TRUNCATE)", params![])
                .await
                .unwrap();
            db.conn.close().await.unwrap();
        });

        let secret = "test-backup-secret-key-at-least-32-bytes";
        let db_url = format!("sqlite:{}", db_file.display());

        let b1 = run_backup(
            dir.path(),
            Path::new("backups"),
            2,
            Some(secret),
            Some(&db_url),
        )
        .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(5));
        let _b2 = run_backup(
            dir.path(),
            Path::new("backups"),
            2,
            Some(secret),
            Some(&db_url),
        )
        .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(5));
        let b3 = run_backup(
            dir.path(),
            Path::new("backups"),
            2,
            Some(secret),
            Some(&db_url),
        )
        .unwrap();

        assert!(!b1.exists());
        assert!(b3.exists());

        let restored = dir.path().join("restored.sqlite");
        run_restore(dir.path(), &b3, &restored, Some(secret)).unwrap();
        rt.block_on(async {
            let restored_url = format!("sqlite:{}", restored.display());
            let db = Db::connect(&restored_url).await.unwrap();
            let row = db
                .query_one("SELECT name FROM items WHERE id = 1", params![])
                .await
                .unwrap()
                .expect("restored row must exist");
            assert_eq!(row.s("name"), "syathir-backup-ok");
        });

        assert!(run_restore(
            dir.path(),
            &b3,
            &restored,
            Some("wrong-secret-key-1234567890")
        )
        .is_err());
    }

    #[test]
    fn backup_decrypt_supports_v2_argon2_aad_and_legacy_sybk1_fallback() {
        let secret = "test-backup-secret-key-at-least-32-bytes";
        let plain = b"important-pg-dump-sql";
        let v2_ct = encrypt_backup_bytes(plain, secret).unwrap();
        assert_eq!(&v2_ct[..5], BACKUP_V2_MAGIC);
        assert_eq!(decrypt_backup_bytes(&v2_ct, secret).unwrap(), plain);

        // Tampering with header salt or nonce must fail authentication.
        let mut tampered_salt = v2_ct.clone();
        tampered_salt[5] ^= 0x01;
        assert!(decrypt_backup_bytes(&tampered_salt, secret).is_err());
        let mut tampered_nonce = v2_ct.clone();
        tampered_nonce[21] ^= 0x01;
        assert!(decrypt_backup_bytes(&tampered_nonce, secret).is_err());

        // Legacy SYBK1 with HKDF storage domain key
        let hkdf_key = derive_key(secret);
        let hkdf_cipher = Aes256Gcm::new_from_slice(&*hkdf_key).unwrap();
        let nonce_bytes = [7u8; 12];
        let hkdf_body = hkdf_cipher
            .encrypt(
                &Nonce::try_from(nonce_bytes.as_slice()).unwrap(),
                plain.as_ref(),
            )
            .unwrap();
        let mut hkdf_payload = Vec::new();
        hkdf_payload.extend_from_slice(BACKUP_LEGACY_MAGIC);
        hkdf_payload.extend_from_slice(&nonce_bytes);
        hkdf_payload.extend_from_slice(&hkdf_body);
        assert_eq!(decrypt_backup_bytes(&hkdf_payload, secret).unwrap(), plain);

        // Legacy SYBK1 with raw SHA-256 key
        let legacy_key = derive_legacy_sha256_key(secret);
        let cipher = Aes256Gcm::new_from_slice(&*legacy_key).unwrap();
        let nonce_bytes = [9u8; 12];
        let legacy_body = cipher
            .encrypt(
                &Nonce::try_from(nonce_bytes.as_slice()).unwrap(),
                plain.as_ref(),
            )
            .unwrap();
        let mut legacy_payload = Vec::new();
        legacy_payload.extend_from_slice(BACKUP_LEGACY_MAGIC);
        legacy_payload.extend_from_slice(&nonce_bytes);
        legacy_payload.extend_from_slice(&legacy_body);
        assert_eq!(
            decrypt_backup_bytes(&legacy_payload, secret).unwrap(),
            plain
        );
    }

    #[test]
    fn parse_mysql_url_handles_ipv6_hosts_and_ports() {
        let p1 = parse_mysql_url("root:secret@[::1]/app_db").unwrap();
        assert_eq!(p1.host, "::1");
        assert_eq!(p1.port, 3306);
        assert_eq!(p1.user.as_deref(), Some("root"));
        assert_eq!(p1.password.as_deref(), Some("secret"));
        assert_eq!(p1.database, "app_db");

        let p2 = parse_mysql_url("admin@[::1]:3307/prod_db?ssl=true").unwrap();
        assert_eq!(p2.host, "::1");
        assert_eq!(p2.port, 3307);
        assert_eq!(p2.user.as_deref(), Some("admin"));
        assert_eq!(p2.password, None);
        assert_eq!(p2.database, "prod_db");

        // Invalid non-IPv6 port must return an error rather than silently defaulting to 3306
        assert!(parse_mysql_url("root:secret@localhost:notaport/app_db").is_err());
        // Leading dash or control chars in host/user must be rejected
        assert!(parse_mysql_url("root:secret@-evil/app_db").is_err());
        assert!(parse_mysql_url("-evil:secret@localhost/app_db").is_err());
        assert!(parse_mysql_url("root%0a:secret@localhost/app_db").is_err());
    }

    #[test]
    fn enforce_retention_only_prunes_backup_prefixed_enc_files() {
        let dir = tempfile::tempdir().unwrap();
        let keep_other = dir.path().join("custom_archive.enc");
        fs::write(&keep_other, b"do-not-delete").unwrap();
        fs::write(dir.path().join("backup_20260101_000001_000.sql.enc"), b"1").unwrap();
        fs::write(dir.path().join("backup_20260101_000002_000.sql.enc"), b"2").unwrap();
        fs::write(dir.path().join("backup_20260101_000003_000.sql.enc"), b"3").unwrap();

        let removed = enforce_retention(dir.path(), 1).unwrap();
        assert_eq!(removed, 2);
        assert!(keep_other.exists());
        assert!(!dir
            .path()
            .join("backup_20260101_000001_000.sql.enc")
            .exists());
        assert!(!dir
            .path()
            .join("backup_20260101_000002_000.sql.enc")
            .exists());
        assert!(dir
            .path()
            .join("backup_20260101_000003_000.sql.enc")
            .exists());
    }
}
