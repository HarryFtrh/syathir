use anyhow::{bail, Context, Result};
use std::fs;
use std::path::Path;
use std::process::Command;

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
}
