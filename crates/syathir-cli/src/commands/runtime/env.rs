use crate::*;

pub(crate) fn key_generate_cmd(path: &Path) -> Result<()> {
    use base64::Engine;
    use zeroize::Zeroizing;
    let root = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let env_path = root.join(".env");
    if !env_path.exists() {
        bail!(".env file not found in {}", root.display());
    }

    let mut raw_bytes = Zeroizing::new([0u8; 32]);
    getrandom::fill(&mut *raw_bytes)
        .map_err(|e| anyhow::anyhow!("Failed to sample CSPRNG entropy for APP_KEY: {e}"))?;
    let encoded = Zeroizing::new(base64::engine::general_purpose::STANDARD.encode(*raw_bytes));
    let key_val = Zeroizing::new(format!("base64:{}", encoded.as_str()));

    let content = Zeroizing::new(fs::read_to_string(&env_path)?);
    let mut replaced = false;
    let new_lines: Vec<String> = content
        .lines()
        .map(|line| {
            if line.starts_with("APP_KEY=") {
                replaced = true;
                format!("APP_KEY={}", key_val.as_str())
            } else {
                line.to_string()
            }
        })
        .collect();

    let new_content = Zeroizing::new(if replaced {
        new_lines.join("\n") + "\n"
    } else {
        format!("{}\nAPP_KEY={}\n", content.as_str(), key_val.as_str())
    });

    crate::env_crypto::write_private_file(&env_path, new_content.as_bytes())?;
    println!("Application key [{}] set successfully.", key_val.as_str());
    Ok(())
}

pub(crate) fn env_encrypt_cmd(
    path: &Path,
    env_file: &Path,
    output: &Path,
    key: Option<String>,
) -> Result<()> {
    use zeroize::{Zeroize, Zeroizing};
    let root = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let in_path = if env_file.is_absolute() {
        env_file.to_path_buf()
    } else {
        root.join(env_file)
    };
    let out_path = if output.is_absolute() {
        output.to_path_buf()
    } else {
        root.join(output)
    };

    if !in_path.exists() {
        bail!("Environment file not found: {}", in_path.display());
    }

    let (mut resolved_key, was_generated) = match key {
        Some(k) if !k.trim().is_empty() => (Zeroizing::new(k), false),
        _ => match std::env::var("APP_KEY") {
            Ok(k) if !k.trim().is_empty() => (Zeroizing::new(k), false),
            _ => {
                use base64::Engine;
                let mut raw_bytes = Zeroizing::new([0u8; 32]);
                getrandom::fill(&mut *raw_bytes)
                    .map_err(|e| anyhow::anyhow!("Failed to sample CSPRNG entropy for key: {e}"))?;
                let encoded =
                    Zeroizing::new(base64::engine::general_purpose::STANDARD.encode(*raw_bytes));
                (Zeroizing::new(format!("base64:{}", encoded.as_str())), true)
            }
        },
    };

    let enc_res = env_crypto::encrypt_env_file(&in_path, &out_path, resolved_key.as_str());
    if enc_res.is_err() {
        resolved_key.zeroize();
        return enc_res;
    }
    println!(
        "✓ Encrypted [{}] -> [{}]",
        in_path.display(),
        out_path.display()
    );
    if was_generated {
        println!("  Encryption Key: {}", resolved_key.as_str());
        println!(
            "  IMPORTANT: Save this key securely or set APP_KEY in your deployment environment!"
        );
    } else {
        println!("  Encryption Key: [using provided --key / APP_KEY]");
    }
    resolved_key.zeroize();
    Ok(())
}

pub(crate) fn env_decrypt_cmd(
    path: &Path,
    env_file: &Path,
    output: &Path,
    key: Option<String>,
    force: bool,
) -> Result<()> {
    use zeroize::Zeroizing;
    let root = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let in_path = if env_file.is_absolute() {
        env_file.to_path_buf()
    } else {
        root.join(env_file)
    };
    let out_path = if output.is_absolute() {
        output.to_path_buf()
    } else {
        root.join(output)
    };

    if !in_path.exists() {
        bail!(
            "Encrypted environment file not found: {}",
            in_path.display()
        );
    }

    if out_path.exists() && !force {
        bail!(
            "Target environment file [{}] already exists. Use --force to overwrite.",
            out_path.display()
        );
    }

    let resolved_key = Zeroizing::new(match key {
        Some(k) if !k.trim().is_empty() => k,
        _ => std::env::var("APP_KEY")
            .context("APP_KEY environment variable is not set. Provide --key <KEY>.")?,
    });

    env_crypto::decrypt_env_file(&in_path, &out_path, resolved_key.as_str())?;
    println!(
        "✓ Decrypted [{}] -> [{}] successfully.",
        in_path.display(),
        out_path.display()
    );
    Ok(())
}

pub(crate) fn down_cmd(
    path: &Path,
    secret: Option<String>,
    retry: u64,
    message: Option<String>,
) -> Result<()> {
    let root = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let storage_dir = root.join("storage");
    if !storage_dir.exists() {
        fs::create_dir_all(&storage_dir)?;
    }
    let down_path = storage_dir.join("down.json");

    let payload = serde_json::json!({
        "time": std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs()),
        "message": message.unwrap_or_else(|| "Application is under maintenance. Please check back shortly.".to_string()),
        "retry": retry,
        "secret": secret,
    });

    let down_json = zeroize::Zeroizing::new(serde_json::to_string_pretty(&payload)?);
    crate::env_crypto::write_private_file(&down_path, down_json.as_bytes())?;
    println!("✓ Application is now in maintenance mode.");
    if let Some(sec) = payload["secret"].as_str() {
        println!("  Secret bypass URL: /{sec}");
        println!("  Secret bypass header: X-Syathir-Bypass: {sec}");
    }
    println!("  Retry-After: {retry} seconds");
    Ok(())
}

pub(crate) fn queue_restart_cmd(path: &Path) -> Result<()> {
    let root = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let marker = root.join(syathir_services::queue::DEFAULT_RESTART_SIGNAL_FILE);
    syathir_services::queue::signal_queue_restart(&marker)
        .with_context(|| format!("Failed to write restart marker {}", marker.display()))?;
    println!("✓ Broadcasting queue restart signal.");
    println!("  Workers will finish their current job, exit gracefully, and be restarted by your supervisor.");
    println!("  Marker: {}", marker.display());
    Ok(())
}

pub(crate) fn queue_pause_cmd(path: &Path) -> Result<()> {
    let root = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let marker = root.join(syathir_services::queue::DEFAULT_PAUSE_SIGNAL_FILE);
    syathir_services::queue::signal_queue_pause(&marker)
        .with_context(|| format!("Failed to write pause marker {}", marker.display()))?;
    println!("⏸ Queue processing paused.");
    println!("  Workers will finish their in-flight jobs and idle without popping new jobs.");
    println!("  Run `syathir queue resume` to resume processing.");
    println!("  Marker: {}", marker.display());
    Ok(())
}

pub(crate) fn queue_resume_cmd(path: &Path) -> Result<()> {
    let root = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let marker = root.join(syathir_services::queue::DEFAULT_PAUSE_SIGNAL_FILE);
    let resumed = syathir_services::queue::signal_queue_resume(&marker)
        .with_context(|| format!("Failed to remove pause marker {}", marker.display()))?;
    if resumed {
        println!("▶ Queue processing resumed.");
        println!("  Workers will immediately resume popping and executing queued jobs.");
    } else {
        println!("Queue was not paused.");
    }
    Ok(())
}

pub(crate) fn up_cmd(path: &Path) -> Result<()> {
    let root = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let down_path = root.join("storage").join("down.json");
    let framework_down_path = root.join("storage").join("framework").join("down");

    let mut removed = false;
    if down_path.exists() {
        fs::remove_file(&down_path)?;
        removed = true;
    }
    if framework_down_path.exists() {
        fs::remove_file(&framework_down_path)?;
        removed = true;
    }

    if removed {
        println!("✓ Application is now live.");
    } else {
        println!("Application was not in maintenance mode.");
    }
    Ok(())
}
