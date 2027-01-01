use anyhow::{bail, Context, Result};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const MAX_COPY_DEPTH: usize = 32;

struct TempDirGuard(PathBuf);

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum VexaTemplate {
    Vue,
    Svelte,
}

impl VexaTemplate {
    pub(crate) fn from_frontend(frontend: &str) -> Option<Self> {
        if frontend.eq_ignore_ascii_case("vexa-vue") {
            Some(Self::Vue)
        } else if frontend.eq_ignore_ascii_case("vexa-svelte") {
            Some(Self::Svelte)
        } else {
            None
        }
    }

    pub(crate) fn from_inertia_frontend(frontend: &str) -> Result<Self> {
        if frontend.eq_ignore_ascii_case("vue") {
            Ok(Self::Vue)
        } else if frontend.eq_ignore_ascii_case("svelte") {
            Ok(Self::Svelte)
        } else if Self::from_frontend(frontend).is_some() {
            bail!(
                "`--vexa-ui` is only for Inertia frontends (`--frontend vue` or `--frontend svelte`); \
                 `--frontend {frontend}` already clones the full Vexa SPA into `web/`."
            );
        } else {
            bail!(
                "`--vexa-ui` requires `--frontend vue` or `--frontend svelte` (got `{frontend}`)."
            );
        }
    }

    pub(crate) const fn default_repo_url(self) -> &'static str {
        match self {
            Self::Vue => "https://github.com/HarryFtrh/vexa-vue.git",
            Self::Svelte => "https://github.com/HarryFtrh/Vexa-Svelte.git",
        }
    }

    pub(crate) const fn env_var_name(self) -> &'static str {
        match self {
            Self::Vue => "SYATHIR_VEXA_VUE_REPO",
            Self::Svelte => "SYATHIR_VEXA_SVELTE_REPO",
        }
    }

    pub(crate) const fn branch(self) -> &'static str {
        "starter"
    }

    pub(crate) const fn fallback_frontend(self) -> &'static str {
        match self {
            Self::Vue => "vue",
            Self::Svelte => "svelte",
        }
    }

    pub(crate) const fn display_name(self) -> &'static str {
        match self {
            Self::Vue => "vexa-vue",
            Self::Svelte => "vexa-svelte",
        }
    }
}

/// Validates a repository URL or local path before passing it to `git clone`.
///
/// Rejects values starting with `-` to prevent git argument injection (e.g. `--upload-pack=...`)
/// as well as empty strings and control characters.
pub(crate) fn validate_repo_url(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        bail!("Vexa repository URL cannot be empty");
    }
    if trimmed.starts_with('-') {
        bail!("Invalid Vexa repository URL `{trimmed}`: repository URL must not start with `-`");
    }
    if trimmed.contains(['\0', '\r', '\n']) {
        bail!("Invalid Vexa repository URL: control characters are not allowed");
    }
    Ok(trimmed.to_string())
}

fn resolve_repo_url(template: VexaTemplate) -> Result<String> {
    let override_val = std::env::var(template.env_var_name()).ok();
    match override_val.as_deref().map(str::trim) {
        Some(val) if !val.is_empty() => validate_repo_url(val),
        _ => validate_repo_url(template.default_repo_url()),
    }
}

pub(crate) fn clone_vexa_template(template: VexaTemplate, target_dir: &Path) -> Result<()> {
    let repo_url = resolve_repo_url(template)?;

    let output = Command::new("git")
        .args([
            "clone",
            "--depth",
            "1",
            "--branch",
            template.branch(),
            "--single-branch",
            "--",
            &repo_url,
        ])
        .arg(target_dir)
        .output()
        .map_err(|e| {
            anyhow::anyhow!(
                "Failed to run `git` while cloning `{}` from `{repo_url}`: {e}.\n\
                 Check that `git` is installed and your network connection is available, \
                 or scaffold with `--frontend {}` instead.",
                template.display_name(),
                template.fallback_frontend(),
            )
        })?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let detail = stderr.trim();
        let detail_suffix = if detail.is_empty() {
            String::new()
        } else {
            format!("\ngit stderr: {detail}")
        };
        bail!(
            "Failed to clone `{}` (branch `{}`) from `{repo_url}` (exit status: {}).{detail_suffix}\n\
             Check your network connection and git setup, or scaffold with `--frontend {}` instead.",
            template.display_name(),
            template.branch(),
            output.status,
            template.fallback_frontend(),
        );
    }

    let nested_git = target_dir.join(".git");
    if nested_git.is_dir() {
        fs::remove_dir_all(&nested_git)
            .with_context(|| format!("remove nested git directory {}", nested_git.display()))?;
    } else if nested_git.exists() {
        fs::remove_file(&nested_git)
            .with_context(|| format!("remove nested git file {}", nested_git.display()))?;
    }

    Ok(())
}

/// Selectively pulls Vexa UI assets (`styles/`, `components/ui/`, `Icon`, `utils/`, plus Svelte
/// rune `stores/`) from the Vexa `starter` branch into an Inertia app's `web/` directory, wiring
/// Tailwind CSS v4 (`@tailwindcss/vite`) and UI dependencies without bringing over SPA routers,
/// Pinia stores, or colliding Inertia composables.
pub(crate) fn pull_vexa_ui_into_inertia(
    template: VexaTemplate,
    root: &Path,
    slug: &str,
) -> Result<()> {
    let suffix = super::generate_secret_hex(8)?;
    let tmp_dir = std::env::temp_dir().join(format!("syathir_vexa_ui_{suffix}"));
    let _guard = TempDirGuard(tmp_dir.clone());

    clone_vexa_template(template, &tmp_dir)?;

    let web_dir = root.join("web");
    fs::create_dir_all(&web_dir)?;

    match template {
        VexaTemplate::Vue => {
            copy_optional_dir(&tmp_dir, "src/styles", &web_dir.join("styles"))?;
            copy_optional_dir(
                &tmp_dir,
                "src/components/ui",
                &web_dir.join("components/ui"),
            )?;
            copy_optional_file(
                &tmp_dir,
                "src/components/Icon.vue",
                &web_dir.join("components/Icon.vue"),
            )?;
            copy_optional_dir(&tmp_dir, "src/utils", &web_dir.join("utils"))?;

            // Remove lightweight starter duplicates so `web/components/ui/` is the single UI kit.
            // Keep `web/composables/useAbility.js` & `web/directives/can.js` intact for Inertia.
            let _ = fs::remove_file(web_dir.join("components/VDataTable.vue"));
            let _ = fs::remove_file(web_dir.join("components/VModal.vue"));

            let app_css = if web_dir.join("styles/main.css").is_file() {
                "@import \"./styles/main.css\";\n".to_string()
            } else if web_dir.join("styles/tokens.css").is_file() {
                "@import \"tailwindcss\";\n@import \"./styles/tokens.css\";\n".to_string()
            } else {
                "@import \"tailwindcss\";\n".to_string()
            };
            fs::write(web_dir.join("app.css"), app_css)?;

            write_vexa_inertia_package_json(&tmp_dir, root, slug, template)?;
            fs::write(
                root.join("vite.config.js"),
                r"import { defineConfig } from 'vite';
import vue from '@vitejs/plugin-vue';
import tailwindcss from '@tailwindcss/vite';
import { fileURLToPath, URL } from 'node:url';

export default defineConfig({
  plugins: [vue(), tailwindcss()],
  resolve: {
    alias: {
      '@': fileURLToPath(new URL('./web', import.meta.url)),
    },
  },
  publicDir: false,
  build: {
    outDir: 'public/build',
    manifest: true,
    rollupOptions: {
      input: 'web/app.js',
    },
  },
});
",
            )?;
        }
        VexaTemplate::Svelte => {
            copy_optional_dir(&tmp_dir, "src/styles", &web_dir.join("styles"))?;
            copy_optional_dir(
                &tmp_dir,
                "src/lib/components/ui",
                &web_dir.join("lib/components/ui"),
            )?;
            copy_optional_file(
                &tmp_dir,
                "src/lib/components/Icon.svelte",
                &web_dir.join("lib/components/Icon.svelte"),
            )?;
            copy_optional_dir(&tmp_dir, "src/lib/stores", &web_dir.join("lib/stores"))?;
            copy_optional_dir(&tmp_dir, "src/lib/utils", &web_dir.join("lib/utils"))?;

            // Remove lightweight starter duplicates so `web/lib/components/ui/` is the single UI kit.
            let _ = fs::remove_file(web_dir.join("components/Modal.svelte"));
            let _ = fs::remove_file(web_dir.join("components/DataTable.svelte"));

            // Shim `#lib/utils/paths` for Inertia (which does not use SvelteKit's `$app/paths`).
            let utils_dir = web_dir.join("lib/utils");
            fs::create_dir_all(&utils_dir)?;
            fs::write(
                utils_dir.join("paths.ts"),
                r"// Inertia-compatible subpath shim (no SvelteKit runtime required).
export function withBase(path: string): string {
  return path.startsWith('/') ? path : `/${path}`;
}

export function stripBase(pathname: string): string {
  return pathname || '/';
}
",
            )?;

            let app_css = if let Some(safe_css) = resolve_safe_subpath(&tmp_dir, "src/app.css") {
                fs::read_to_string(safe_css)
                    .unwrap_or_else(|_| "@import \"tailwindcss\";\n".to_string())
            } else if web_dir.join("styles/tokens.css").is_file() {
                "@import \"tailwindcss\";\n@import \"./styles/tokens.css\";\n".to_string()
            } else {
                "@import \"tailwindcss\";\n".to_string()
            };
            fs::write(web_dir.join("app.css"), app_css)?;

            write_vexa_inertia_package_json(&tmp_dir, root, slug, template)?;
            fs::write(
                root.join("vite.config.js"),
                r"import { defineConfig } from 'vite';
import { svelte } from '@sveltejs/vite-plugin-svelte';
import tailwindcss from '@tailwindcss/vite';
import { fileURLToPath, URL } from 'node:url';

export default defineConfig({
  plugins: [svelte(), tailwindcss()],
  resolve: {
    alias: {
      '@': fileURLToPath(new URL('./web', import.meta.url)),
      '#lib': fileURLToPath(new URL('./web/lib', import.meta.url)),
    },
  },
  publicDir: false,
  build: {
    outDir: 'public/build',
    manifest: true,
    rollupOptions: {
      input: 'web/app.js',
    },
  },
});
",
            )?;
        }
    }

    // Tailwind CSS v4 uses `@tailwindcss/vite`; remove Tailwind v3 configs if present.
    let _ = fs::remove_file(root.join("postcss.config.js"));
    let _ = fs::remove_file(root.join("tailwind.config.js"));

    Ok(())
}

/// Walks every component of `rel` beneath `root`, rejecting any symlink along the path.
fn resolve_safe_subpath(root: &Path, rel: &str) -> Option<PathBuf> {
    let mut cur = root.to_path_buf();
    for comp in Path::new(rel).components() {
        match comp {
            std::path::Component::Normal(seg) => {
                cur.push(seg);
                let meta = fs::symlink_metadata(&cur).ok()?;
                if meta.file_type().is_symlink() {
                    return None;
                }
            }
            _ => return None,
        }
    }
    Some(cur)
}

fn copy_optional_file(root: &Path, rel: &str, dst: &Path) -> Result<()> {
    let Some(src) = resolve_safe_subpath(root, rel) else {
        return Ok(());
    };
    let Ok(meta) = fs::symlink_metadata(&src) else {
        return Ok(());
    };
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Ok(());
    }
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::copy(&src, dst).with_context(|| format!("copy {} -> {}", src.display(), dst.display()))?;
    Ok(())
}

fn copy_optional_dir(root: &Path, rel: &str, dst: &Path) -> Result<()> {
    let Some(src) = resolve_safe_subpath(root, rel) else {
        return Ok(());
    };
    let Ok(meta) = fs::symlink_metadata(&src) else {
        return Ok(());
    };
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Ok(());
    }
    copy_dir_no_symlinks(&src, dst, 0)
}

fn copy_dir_no_symlinks(src: &Path, dst: &Path, depth: usize) -> Result<()> {
    if depth >= MAX_COPY_DEPTH {
        return Ok(());
    }
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)?.flatten() {
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        let target = dst.join(entry.file_name());
        if meta.is_dir() {
            copy_dir_no_symlinks(&path, &target, depth + 1)?;
        } else if meta.is_file() {
            fs::copy(&path, &target)
                .with_context(|| format!("copy {} -> {}", path.display(), target.display()))?;
        }
    }
    Ok(())
}

fn write_vexa_inertia_package_json(
    vexa_root: &Path,
    app_root: &Path,
    slug: &str,
    template: VexaTemplate,
) -> Result<()> {
    let mut deps = serde_json::Map::new();
    let mut dev_deps = serde_json::Map::new();

    if let Some(safe_pkg) = resolve_safe_subpath(vexa_root, "package.json") {
        if let Ok(raw) = fs::read_to_string(safe_pkg) {
            if let Ok(parsed) = serde_json::from_str::<serde_json::Value>(&raw) {
                if let Some(obj) = parsed.get("dependencies").and_then(|v| v.as_object()) {
                    for (k, v) in obj {
                        if is_spa_only_dep(k) {
                            continue;
                        }
                        deps.insert(k.clone(), v.clone());
                    }
                }
            }
        }
    }

    let (format_glob, typecheck_cmd) = match template {
        VexaTemplate::Vue => {
            deps.entry("vue".to_string())
                .or_insert_with(|| serde_json::Value::String("^3.5.0".to_string()));
            dev_deps.insert(
                "@inertiajs/vue3".to_string(),
                serde_json::Value::String("^2.0.0".to_string()),
            );
            dev_deps.insert(
                "@vitejs/plugin-vue".to_string(),
                serde_json::Value::String("^5.2.0".to_string()),
            );
            dev_deps.insert(
                "eslint-plugin-vue".to_string(),
                serde_json::Value::String("^9.32.0".to_string()),
            );
            dev_deps.insert(
                "vue-tsc".to_string(),
                serde_json::Value::String("^2.2.0".to_string()),
            );
            ("web/**/*.{js,ts,vue,css}", "vue-tsc --noEmit")
        }
        VexaTemplate::Svelte => {
            deps.entry("svelte".to_string())
                .or_insert_with(|| serde_json::Value::String("^5.0.0".to_string()));
            dev_deps.insert(
                "@inertiajs/svelte".to_string(),
                serde_json::Value::String("^2.0.0".to_string()),
            );
            dev_deps.insert(
                "@sveltejs/vite-plugin-svelte".to_string(),
                serde_json::Value::String("^5.0.0".to_string()),
            );
            dev_deps.insert(
                "eslint-plugin-svelte".to_string(),
                serde_json::Value::String("^2.46.0".to_string()),
            );
            dev_deps.insert(
                "prettier-plugin-svelte".to_string(),
                serde_json::Value::String("^3.3.2".to_string()),
            );
            dev_deps.insert(
                "svelte-check".to_string(),
                serde_json::Value::String("^4.1.0".to_string()),
            );
            (
                "web/**/*.{js,ts,svelte,css}",
                "svelte-check --tsconfig ./tsconfig.json",
            )
        }
    };
    dev_deps.insert(
        "@eslint/js".to_string(),
        serde_json::Value::String("^9.18.0".to_string()),
    );
    dev_deps.insert(
        "@tailwindcss/vite".to_string(),
        serde_json::Value::String("^4.0.0".to_string()),
    );
    dev_deps.insert(
        "eslint".to_string(),
        serde_json::Value::String("^9.18.0".to_string()),
    );
    dev_deps.insert(
        "globals".to_string(),
        serde_json::Value::String("^16.0.0".to_string()),
    );
    dev_deps.insert(
        "knip".to_string(),
        serde_json::Value::String("^5.43.0".to_string()),
    );
    dev_deps.insert(
        "prettier".to_string(),
        serde_json::Value::String("^3.4.2".to_string()),
    );
    dev_deps.insert(
        "tailwindcss".to_string(),
        serde_json::Value::String("^4.0.0".to_string()),
    );
    dev_deps.insert(
        "typescript".to_string(),
        serde_json::Value::String("^5.7.0".to_string()),
    );
    dev_deps.insert(
        "typescript-eslint".to_string(),
        serde_json::Value::String("^8.20.0".to_string()),
    );
    dev_deps.insert(
        "vite".to_string(),
        serde_json::Value::String("^6.0.0".to_string()),
    );

    let pkg = serde_json::json!({
        "name": slug,
        "private": true,
        "type": "module",
        "scripts": {
            "dev": "vite",
            "build": "vite build",
            "lint": "eslint web",
            "lint:fix": "eslint web --fix",
            "format": format!("prettier --write \"{format_glob}\""),
            "format:check": format!("prettier --check \"{format_glob}\""),
            "typecheck": typecheck_cmd,
            "knip": "knip"
        },
        "dependencies": deps,
        "devDependencies": dev_deps
    });

    fs::write(
        app_root.join("package.json"),
        format!("{}\n", serde_json::to_string_pretty(&pkg)?),
    )?;
    Ok(())
}

fn is_spa_only_dep(name: &str) -> bool {
    matches!(
        name,
        "vue-router" | "pinia" | "pinia-plugin-persistedstate" | "@sveltejs/kit"
    ) || name.starts_with("@sveltejs/adapter-")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    static ENV_LOCK: Mutex<()> = Mutex::new(());

    struct EnvGuard {
        key: &'static str,
        prev: Option<String>,
    }

    impl EnvGuard {
        fn set(key: &'static str, value: &str) -> Self {
            let prev = std::env::var(key).ok();
            std::env::set_var(key, value);
            Self { key, prev }
        }
    }

    impl Drop for EnvGuard {
        fn drop(&mut self) {
            if let Some(ref prev) = self.prev {
                std::env::set_var(self.key, prev);
            } else {
                std::env::remove_var(self.key);
            }
        }
    }

    #[test]
    fn from_frontend_matches_case_insensitively() {
        assert_eq!(
            VexaTemplate::from_frontend("vexa-vue"),
            Some(VexaTemplate::Vue)
        );
        assert_eq!(
            VexaTemplate::from_frontend("VEXA-VUE"),
            Some(VexaTemplate::Vue)
        );
        assert_eq!(
            VexaTemplate::from_frontend("Vexa-Vue"),
            Some(VexaTemplate::Vue)
        );
        assert_eq!(
            VexaTemplate::from_frontend("vexa-svelte"),
            Some(VexaTemplate::Svelte)
        );
        assert_eq!(
            VexaTemplate::from_frontend("VEXA-SVELTE"),
            Some(VexaTemplate::Svelte)
        );
        assert_eq!(VexaTemplate::from_frontend("vue"), None);
        assert_eq!(VexaTemplate::from_frontend("svelte"), None);
        assert_eq!(VexaTemplate::from_frontend("react"), None);
        assert_eq!(VexaTemplate::from_frontend("api"), None);
    }

    #[test]
    fn validate_repo_url_rejects_argument_injection() {
        for bad in [
            "-u",
            "--upload-pack=evil",
            "  --config=core.sshCommand=evil",
            "",
            "   ",
            "https://example.com/repo.git\n--upload-pack=evil",
        ] {
            assert!(
                validate_repo_url(bad).is_err(),
                "expected `{bad}` to be rejected"
            );
        }

        assert_eq!(
            validate_repo_url("https://github.com/HarryFtrh/vexa-vue.git").unwrap(),
            "https://github.com/HarryFtrh/vexa-vue.git"
        );
        assert_eq!(
            validate_repo_url("  /tmp/local-vexa-repo  ").unwrap(),
            "/tmp/local-vexa-repo"
        );
    }

    #[test]
    fn new_app_clones_vexa_vue_from_local_repo_and_strips_git_dir() {
        let _lock = ENV_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);

        let tmp = tempfile::tempdir().unwrap();
        let src_repo = tmp.path().join("vexa-vue-origin");
        fs::create_dir_all(src_repo.join("src")).unwrap();

        let run_git = |args: &[&str]| {
            let status = Command::new("git")
                .args(args)
                .current_dir(&src_repo)
                .status()
                .expect("git command should execute");
            assert!(status.success(), "git {args:?} failed with {status}");
        };

        run_git(&["init"]);
        run_git(&["checkout", "-b", "starter"]);
        run_git(&["config", "user.email", "test@syathir.local"]);
        run_git(&["config", "user.name", "Syathir Test"]);

        fs::write(
            src_repo.join("package.json"),
            r#"{"name":"vexa-vue-starter","private":true}"#,
        )
        .unwrap();
        fs::write(
            src_repo.join("src/App.vue"),
            "<template><div>Vexa Vue Starter</div></template>\n",
        )
        .unwrap();

        run_git(&["add", "."]);
        run_git(&["commit", "-m", "Initial starter commit"]);

        let _guard = EnvGuard::set(
            "SYATHIR_VEXA_VUE_REPO",
            src_repo.to_str().expect("temp path is valid UTF-8"),
        );

        let workspace = tmp.path().join("workspace");
        fs::create_dir_all(&workspace).unwrap();

        crate::scaffold::new_app("vexa_app", &workspace, "vexa-vue")
            .expect("new_app with vexa-vue should succeed");

        let app_root = workspace.join("vexa_app");
        assert!(app_root.join("Cargo.toml").exists());
        assert!(app_root.join("web/package.json").exists());
        assert!(app_root.join("web/src/App.vue").exists());
        assert!(
            !app_root.join("web/.git").exists(),
            "nested web/.git must be stripped after clone"
        );
        assert!(
            !app_root.join("package.json").exists(),
            "root package.json must not be created for vexa-vue"
        );
        assert!(
            !app_root.join("vite.config.js").exists(),
            "root vite.config.js must not be created for vexa-vue"
        );
        assert!(
            !app_root.join("tailwind.config.js").exists(),
            "root tailwind.config.js must not be created for vexa-vue"
        );
        assert!(
            !app_root.join("public").exists(),
            "root public/ must not be created for vexa-vue SPA"
        );
        let cargo_toml = fs::read_to_string(app_root.join("Cargo.toml")).unwrap();
        assert!(
            !cargo_toml.contains(r#"features = ["inertia"]"#),
            "vexa-vue backend should be pure API without inertia feature"
        );
        let main_rs = fs::read_to_string(app_root.join("src/main.rs")).unwrap();
        assert!(
            !main_rs.contains("inertia.render"),
            "vexa-vue backend main.rs should be pure API without inertia.render"
        );
    }

    #[test]
    fn clone_vexa_template_rejects_injected_env_and_gives_actionable_error_on_failure() {
        let _lock = ENV_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let tmp = tempfile::tempdir().unwrap();

        {
            let _guard = EnvGuard::set("SYATHIR_VEXA_SVELTE_REPO", "--upload-pack=evil");
            let err = clone_vexa_template(VexaTemplate::Svelte, &tmp.path().join("web1"))
                .expect_err("argument injection must fail");
            assert!(
                err.to_string().contains("must not start with `-`"),
                "unexpected error: {err}"
            );
        }

        {
            let missing = tmp.path().join("does-not-exist-repo");
            let _guard = EnvGuard::set(
                "SYATHIR_VEXA_SVELTE_REPO",
                missing.to_str().expect("temp path is valid UTF-8"),
            );
            let err = clone_vexa_template(VexaTemplate::Svelte, &tmp.path().join("web2"))
                .expect_err("missing repo must fail");
            let msg = err.to_string();
            assert!(
                msg.contains("--frontend svelte"),
                "error should suggest fallback frontend: {msg}"
            );
            assert!(
                msg.contains("network"),
                "error should mention network/git troubleshooting: {msg}"
            );
        }
    }

    #[test]
    fn vexa_ui_rejects_non_vue_svelte_frontends_without_creating_dir() {
        let tmp = tempfile::tempdir().unwrap();
        for invalid in ["react", "api", "none", "vexa-vue", "vexa-svelte"] {
            let app_name = format!("bad_{}", invalid.replace('-', "_"));
            let err = crate::scaffold::new_app_with_options(&app_name, tmp.path(), invalid, true)
                .expect_err("invalid --vexa-ui frontend must fail");
            assert!(
                err.to_string().contains("--vexa-ui"),
                "unexpected error for {invalid}: {err}"
            );
            assert!(
                !tmp.path().join(&app_name).exists(),
                "directory must not be created when validation fails"
            );
        }
    }

    #[test]
    fn new_app_with_vexa_ui_pulls_selective_vue_and_svelte_ui_into_inertia() {
        let _lock = ENV_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let tmp = tempfile::tempdir().unwrap();

        // 1. Mock vexa-vue starter repo
        let vue_repo = tmp.path().join("vexa-vue-ui-origin");
        fs::create_dir_all(vue_repo.join("src/styles")).unwrap();
        fs::create_dir_all(vue_repo.join("src/components/ui/primitives")).unwrap();
        fs::create_dir_all(vue_repo.join("src/composables")).unwrap();
        fs::create_dir_all(vue_repo.join("src/utils")).unwrap();
        fs::create_dir_all(vue_repo.join("src/views")).unwrap();
        fs::create_dir_all(vue_repo.join("src/router")).unwrap();
        fs::write(
            vue_repo.join("package.json"),
            r#"{"name":"vexa-vue","dependencies":{"vue":"^3.5.0","vue-router":"^5.0.0","pinia":"^4.0.0","@lucide/vue":"^0.500.0","decimal.js":"^10.4.0"}}"#,
        )
        .unwrap();
        fs::write(
            vue_repo.join("src/styles/main.css"),
            "@import \"tailwindcss\";\n",
        )
        .unwrap();
        fs::write(
            vue_repo.join("src/components/ui/primitives/VButton.vue"),
            "<template><button /></template>\n",
        )
        .unwrap();
        fs::write(vue_repo.join("src/components/Icon.vue"), "<template />\n").unwrap();
        fs::write(
            vue_repo.join("src/composables/useAbility.ts"),
            "import { useAbilityStore } from '@/stores/ability'; export const useAbility = () => useAbilityStore();\n",
        )
        .unwrap();
        fs::write(
            vue_repo.join("src/utils/cn.ts"),
            "export const cn = () => '';\n",
        )
        .unwrap();
        fs::write(vue_repo.join("src/views/SpaOnly.vue"), "<template />\n").unwrap();
        fs::write(vue_repo.join("src/router/index.ts"), "export default {};\n").unwrap();

        let git = |dir: &Path, args: &[&str]| {
            let status = Command::new("git")
                .args(args)
                .current_dir(dir)
                .status()
                .expect("git must be installed");
            assert!(status.success(), "git {args:?} failed");
        };
        git(&vue_repo, &["init"]);
        git(&vue_repo, &["checkout", "-b", "starter"]);
        git(&vue_repo, &["config", "user.email", "test@syathir.local"]);
        git(&vue_repo, &["config", "user.name", "Syathir Test"]);
        git(&vue_repo, &["add", "."]);
        git(&vue_repo, &["commit", "-m", "init vue starter"]);

        let ws = tmp.path().join("ws");
        fs::create_dir_all(&ws).unwrap();
        {
            let _guard = EnvGuard::set(
                "SYATHIR_VEXA_VUE_REPO",
                vue_repo.to_str().expect("valid UTF-8"),
            );
            crate::scaffold::new_app_with_options("inertia_vue_vexa", &ws, "vue", true)
                .expect("vue --vexa-ui should succeed");
        }
        let vue_app = ws.join("inertia_vue_vexa");
        assert!(vue_app.join("web/pages/Welcome.vue").is_file());
        assert!(vue_app.join("web/styles/main.css").is_file());
        assert!(vue_app
            .join("web/components/ui/primitives/VButton.vue")
            .is_file());
        assert!(vue_app.join("web/components/Icon.vue").is_file());
        assert!(vue_app.join("web/composables/useAbility.js").is_file());
        assert!(!vue_app.join("web/composables/useAbility.ts").exists());
        assert!(!vue_app.join("web/components/VDataTable.vue").exists());
        assert!(!vue_app.join("web/components/VModal.vue").exists());
        assert!(vue_app.join("web/utils/cn.ts").is_file());
        assert!(!vue_app.join("web/views").exists());
        assert!(!vue_app.join("web/router").exists());
        assert!(!vue_app.join("postcss.config.js").exists());
        assert!(!vue_app.join("tailwind.config.js").exists());
        let vue_pkg = fs::read_to_string(vue_app.join("package.json")).unwrap();
        assert!(vue_pkg.contains("@inertiajs/vue3"));
        assert!(vue_pkg.contains("@tailwindcss/vite"));
        assert!(vue_pkg.contains("@lucide/vue"));
        assert!(!vue_pkg.contains("vue-router"));
        assert!(!vue_pkg.contains("pinia"));
        let vue_css = fs::read_to_string(vue_app.join("web/app.css")).unwrap();
        assert!(vue_css.contains("./styles/main.css"));

        // 2. Mock vexa-svelte starter repo
        let svelte_repo = tmp.path().join("vexa-svelte-ui-origin");
        fs::create_dir_all(svelte_repo.join("src/styles")).unwrap();
        fs::create_dir_all(svelte_repo.join("src/lib/components/ui/primitives")).unwrap();
        fs::create_dir_all(svelte_repo.join("src/lib/stores")).unwrap();
        fs::create_dir_all(svelte_repo.join("src/lib/utils")).unwrap();
        fs::create_dir_all(svelte_repo.join("src/routes")).unwrap();
        fs::write(
            svelte_repo.join("package.json"),
            r#"{"name":"vexa-svelte","dependencies":{"svelte":"^5.0.0","@sveltejs/kit":"^2.0.0","@sveltejs/adapter-static":"^3.0.0","@lucide/svelte":"^0.500.0"}}"#,
        )
        .unwrap();
        fs::write(
            svelte_repo.join("src/app.css"),
            "@import \"tailwindcss\";\n@import \"./styles/tokens.css\";\n",
        )
        .unwrap();
        fs::write(svelte_repo.join("src/styles/tokens.css"), ":root {}\n").unwrap();
        fs::write(
            svelte_repo.join("src/lib/components/ui/primitives/VButton.svelte"),
            "<button></button>\n",
        )
        .unwrap();
        fs::write(
            svelte_repo.join("src/lib/components/Icon.svelte"),
            "<svg></svg>\n",
        )
        .unwrap();
        fs::write(
            svelte_repo.join("src/lib/stores/toast.svelte.ts"),
            "export const toast = {};\n",
        )
        .unwrap();
        fs::write(
            svelte_repo.join("src/lib/utils/paths.ts"),
            "import { base } from '$app/paths'; export const withBase = (p: string) => base + p;\n",
        )
        .unwrap();
        fs::write(svelte_repo.join("src/routes/+page.svelte"), "<div />\n").unwrap();

        git(&svelte_repo, &["init"]);
        git(&svelte_repo, &["checkout", "-b", "starter"]);
        git(
            &svelte_repo,
            &["config", "user.email", "test@syathir.local"],
        );
        git(&svelte_repo, &["config", "user.name", "Syathir Test"]);
        git(&svelte_repo, &["add", "."]);
        git(&svelte_repo, &["commit", "-m", "init svelte starter"]);

        {
            let _guard = EnvGuard::set(
                "SYATHIR_VEXA_SVELTE_REPO",
                svelte_repo.to_str().expect("valid UTF-8"),
            );
            crate::scaffold::new_app_with_options("inertia_svelte_vexa", &ws, "svelte", true)
                .expect("svelte --vexa-ui should succeed");
        }
        let svelte_app = ws.join("inertia_svelte_vexa");
        assert!(svelte_app.join("web/pages/Welcome.svelte").is_file());
        assert!(svelte_app.join("web/styles/tokens.css").is_file());
        assert!(svelte_app
            .join("web/lib/components/ui/primitives/VButton.svelte")
            .is_file());
        assert!(svelte_app.join("web/lib/components/Icon.svelte").is_file());
        assert!(svelte_app.join("web/lib/stores/toast.svelte.ts").is_file());
        assert!(!svelte_app.join("web/components/Modal.svelte").exists());
        assert!(!svelte_app.join("web/components/DataTable.svelte").exists());
        assert!(!svelte_app.join("web/routes").exists());
        let paths_shim = fs::read_to_string(svelte_app.join("web/lib/utils/paths.ts")).unwrap();
        assert!(!paths_shim.contains("$app/paths"));
        assert!(paths_shim.contains("export function withBase"));
        let svelte_pkg = fs::read_to_string(svelte_app.join("package.json")).unwrap();
        assert!(svelte_pkg.contains("@inertiajs/svelte"));
        assert!(svelte_pkg.contains("@tailwindcss/vite"));
        assert!(svelte_pkg.contains("@lucide/svelte"));
        assert!(!svelte_pkg.contains("@sveltejs/kit"));
        assert!(!svelte_pkg.contains("@sveltejs/adapter-static"));
        assert!(svelte_app.join("tsconfig.json").is_file());
        let svelte_tsconfig = fs::read_to_string(svelte_app.join("tsconfig.json")).unwrap();
        assert!(svelte_tsconfig.contains("\"@/*\": [\"./web/*\"]"));
        assert!(svelte_tsconfig.contains("\"#lib/*\": [\"./web/lib/*\"]"));
        assert!(vue_app.join("tsconfig.json").is_file());
        assert!(vue_app.join("web/env.d.ts").is_file());
        let svelte_vite = fs::read_to_string(svelte_app.join("vite.config.js")).unwrap();
        assert!(svelte_vite.contains("#lib"));
    }
}
