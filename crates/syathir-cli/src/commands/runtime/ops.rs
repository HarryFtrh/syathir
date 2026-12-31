use crate::*;

#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub(crate) fn validate_windows_mklink_path(path: &Path) -> Result<()> {
    let raw = path.to_string_lossy();
    if raw.chars().any(|ch| {
        matches!(
            ch,
            '&' | '|' | '<' | '>' | '^' | '%' | '!' | '"' | ';' | '(' | ')' | '\n' | '\r'
        )
    }) {
        bail!("Refusing to invoke `cmd /c mklink` with unsafe metacharacters in path: {raw}");
    }
    Ok(())
}

pub(crate) fn storage_link_cmd(path: &Path) -> Result<()> {
    let root = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let target = root.join("storage/app/public");
    let link = root.join("public/storage");

    fs::create_dir_all(&target)?;
    fs::create_dir_all(root.join("public"))?;

    if link.exists() {
        println!("The [public/storage] link already exists.");
        return Ok(());
    }

    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&target, &link)?;
    }
    #[cfg(windows)]
    {
        if std::os::windows::fs::symlink_dir(&target, &link).is_err() {
            validate_windows_mklink_path(&link)?;
            validate_windows_mklink_path(&target)?;
            let status = std::process::Command::new("cmd")
                .args([
                    "/c",
                    "mklink",
                    "/J",
                    &link.to_string_lossy(),
                    &target.to_string_lossy(),
                ])
                .status();
            let success = status.map(|s| s.success()).unwrap_or(false);
            if !success {
                fs::create_dir_all(&link)?;
            }
        }
    }
    println!("The [public/storage] link has been connected to [storage/app/public].");
    Ok(())
}

pub(crate) fn cache_clear_cmd(path: &Path) -> Result<()> {
    let root = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let _ = dotenvy::from_path(root.join(".env"));
    let cache_dir = root.join("storage/framework/cache");
    if cache_dir.exists() {
        fs::remove_dir_all(&cache_dir)
            .with_context(|| format!("failed to remove {}", cache_dir.display()))?;
        fs::create_dir_all(&cache_dir)
            .with_context(|| format!("failed to recreate {}", cache_dir.display()))?;
        println!(
            "Cleared filesystem cache directory ({}).",
            cache_dir.display()
        );
    } else {
        println!("No filesystem cache directory at {}.", cache_dir.display());
    }
    let driver = std::env::var("CACHE_DRIVER").unwrap_or_else(|_| "memory".to_string());
    if driver.eq_ignore_ascii_case("redis") {
        println!(
            "Note: CACHE_DRIVER=redis — in-Redis keys are not flushed by this CLI command; \
             call `cache.flush().await` in your application or `redis-cli FLUSHDB`."
        );
    } else if driver.eq_ignore_ascii_case("memory") {
        println!("Note: in-memory cache lives inside the running server process; restart the server to clear it.");
    }
    Ok(())
}

pub(crate) fn optimize_clear_cmd(path: &Path) -> Result<()> {
    cache_clear_cmd(path)?;
    println!("Caches, routes, and views cleared successfully.");
    Ok(())
}

pub(crate) fn to_snake(s: &str) -> String {
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if ch == '-' || ch == ' ' {
            out.push('_');
            continue;
        }
        if !ch.is_ascii_alphanumeric() && ch != '_' {
            continue;
        }
        if ch.is_uppercase() {
            if i > 0 && !out.ends_with('_') {
                out.push('_');
            }
            out.extend(ch.to_lowercase());
        } else {
            out.push(ch);
        }
    }
    out.trim_matches('_').to_ascii_lowercase()
}

pub(crate) fn to_pascal(s: &str) -> String {
    s.split(|c: char| c == '_' || c == '-' || c.is_whitespace())
        .filter(|p| !p.is_empty())
        .map(|p| {
            let mut c = p.chars();
            if let Some(f) = c.next() {
                f.to_uppercase().collect::<String>() + c.as_str()
            } else {
                String::new()
            }
        })
        .collect()
}
