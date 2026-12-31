use crate::*;

pub(crate) fn serve_cmd(path: &Path) -> Result<()> {
    let root = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    if !root.join("Cargo.toml").exists() {
        bail!("no Cargo.toml in {}", root.display());
    }
    let _ = dotenvy::from_path(root.join(".env"));
    crate::check::enforce_module_boundaries(&root)?;
    println!("syathir serve — cargo run @ {}", root.display());
    let status = std::process::Command::new("cargo")
        .arg("run")
        .current_dir(&root)
        .status()
        .context("spawn cargo run")?;
    if !status.success() {
        bail!("cargo run failed with {status}");
    }
    Ok(())
}

pub(crate) fn dir_fingerprint(dir: &Path) -> u64 {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};

    fn walk(p: &Path, h: &mut DefaultHasher) {
        let Ok(entries) = std::fs::read_dir(p) else {
            return;
        };
        let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        paths.sort();
        for path in paths {
            let Ok(sym_meta) = std::fs::symlink_metadata(&path) else {
                continue;
            };
            if sym_meta.file_type().is_symlink() {
                continue;
            }
            if sym_meta.is_dir() {
                walk(&path, h);
            } else if path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| matches!(e, "rs" | "toml" | "sql" | "env"))
            {
                path.hash(h);
                if let Ok(meta) = std::fs::metadata(&path) {
                    meta.len().hash(h);
                    if let Ok(mod_t) = meta.modified() {
                        if let Ok(dur) = mod_t.duration_since(std::time::UNIX_EPOCH) {
                            dur.as_nanos().hash(h);
                        }
                    }
                }
            }
        }
    }

    let mut hasher = DefaultHasher::new();
    walk(&dir.join("src"), &mut hasher);
    if let Ok(meta) = std::fs::metadata(dir.join("Cargo.toml")) {
        meta.len().hash(&mut hasher);
        if let Ok(mod_t) = meta.modified() {
            if let Ok(dur) = mod_t.duration_since(std::time::UNIX_EPOCH) {
                dur.as_nanos().hash(&mut hasher);
            }
        }
    }
    hasher.finish()
}

pub(crate) fn dev_watch_cmd(
    path: &Path,
    args: &str,
    with_worker: bool,
    with_frontend: bool,
) -> Result<()> {
    let base = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());

    let root = if base.join("Cargo.toml").exists() {
        base.clone()
    } else if base.join("backend/Cargo.toml").exists() {
        base.join("backend")
    } else {
        bail!(
            "no Cargo.toml in {} or {}/backend",
            base.display(),
            base.display()
        );
    };
    let _ = dotenvy::from_path(root.join(".env"));
    crate::check::enforce_module_boundaries(&root)?;
    let extra_args: Vec<&str> = args.split_whitespace().collect();
    println!(
        "syathir dev — watching src/ & Cargo.toml @ {} (worker={}, frontend={})",
        root.display(),
        with_worker,
        with_frontend
    );

    struct ChildGuard(Option<std::process::Child>);
    impl ChildGuard {
        fn replace(&mut self, next: Option<std::process::Child>) {
            self.kill_and_wait();
            self.0 = next;
        }
        fn kill_and_wait(&mut self) {
            if let Some(mut c) = self.0.take() {
                let _ = c.kill();
                let _ = c.wait();
            }
        }
    }
    impl Drop for ChildGuard {
        fn drop(&mut self) {
            self.kill_and_wait();
        }
    }

    let _frontend_child = ChildGuard(if with_frontend {
        let fe_dir = if base.join("frontend/package.json").exists() {
            Some(base.join("frontend"))
        } else if base.join("package.json").exists() {
            Some(base.clone())
        } else {
            None
        };
        if let Some(dir) = fe_dir {
            println!(
                "[syathir dev] starting Vite frontend @ {}...",
                dir.display()
            );
            std::process::Command::new("npm")
                .args(["run", "dev"])
                .current_dir(&dir)
                .spawn()
                .map_err(|e| {
                    eprintln!("[syathir dev] failed to start frontend (`npm run dev`): {e}");
                })
                .ok()
        } else {
            None
        }
    } else {
        None
    });

    let mut child = ChildGuard(None);
    let mut worker_child = ChildGuard(None);
    let mut last_fp: u64 = 0;

    loop {
        let fp = dir_fingerprint(&root);
        if fp != last_fp {
            worker_child.kill_and_wait();
            if child.0.is_some() {
                println!("\n[syathir dev] change detected — restarting server...");
                child.kill_and_wait();
            } else {
                println!("[syathir dev] building & starting server...");
            }
            last_fp = fp;

            let build = std::process::Command::new("cargo")
                .arg("build")
                .current_dir(&root)
                .status()
                .context("spawn cargo build")?;

            if build.success() {
                // Spawn the compiled binary directly when discoverable so Child::kill()
                // terminates the actual server/worker instead of only the `cargo run` wrapper.
                let direct_bin = resolve_dev_binary(&root);
                let mut cmd = if let Some(ref bin) = direct_bin {
                    std::process::Command::new(bin)
                } else {
                    let mut c = std::process::Command::new("cargo");
                    c.arg("run").arg("--");
                    c
                };
                for a in &extra_args {
                    cmd.arg(a);
                }
                cmd.current_dir(&root);
                match cmd.spawn() {
                    Ok(c) => child.replace(Some(c)),
                    Err(e) => eprintln!("[syathir dev] failed to spawn server: {e}"),
                }

                if with_worker {
                    println!("[syathir dev] starting queue worker...");
                    let mut wcmd = if let Some(ref bin) = direct_bin {
                        let mut c = std::process::Command::new(bin);
                        c.arg("work");
                        c
                    } else {
                        let mut c = std::process::Command::new("cargo");
                        c.args(["run", "--", "work"]);
                        c
                    };
                    match wcmd.current_dir(&root).spawn() {
                        Ok(w) => worker_child.replace(Some(w)),
                        Err(e) => eprintln!("[syathir dev] failed to spawn worker: {e}"),
                    }
                }
            } else {
                eprintln!("[syathir dev] build failed — waiting for next file change...");
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(600));
    }
}

fn resolve_dev_binary(root: &std::path::Path) -> Option<std::path::PathBuf> {
    let manifest = std::fs::read_to_string(root.join("Cargo.toml")).ok()?;
    let mut in_package = false;
    let mut pkg_name: Option<String> = None;
    for line in manifest.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            in_package = trimmed == "[package]";
            continue;
        }
        if in_package {
            if let Some(rest) = trimmed.strip_prefix("name") {
                let rest = rest.trim_start();
                if let Some(val) = rest.strip_prefix('=') {
                    let name = val.trim().trim_matches('"').trim_matches('\'');
                    if !name.is_empty() {
                        pkg_name = Some(name.to_string());
                        break;
                    }
                }
            }
        }
    }
    let name = pkg_name?;
    let exe_name = if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name
    };
    let candidate = root.join("target").join("debug").join(exe_name);
    candidate.is_file().then_some(candidate)
}
