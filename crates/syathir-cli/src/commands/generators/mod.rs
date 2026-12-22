use crate::*;

pub(crate) fn add(kind: AddKind, name: &str, root: &Path) -> Result<()> {
    match kind {
        AddKind::Controller => add_controller(name, root)?,
        AddKind::Service => add_service(name, root)?,
        AddKind::Repository => add_repository(name, root)?,
        AddKind::Model => add_model(name, root)?,
        AddKind::Migration => add_migration(name, root)?,
        AddKind::Job => {
            warn_if_missing_feature(root, "queue", "job");
            add_job(name, root)?;
        }
        AddKind::Event => {
            warn_if_missing_feature(root, "event", "event");
            add_event(name, root)?;
        }
        AddKind::Listener => {
            warn_if_missing_feature(root, "event", "listener");
            add_listener(name, root)?;
        }
        AddKind::Mail => {
            warn_if_missing_feature(root, "mail", "mail");
            add_mail(name, root)?;
        }
        AddKind::Notification => {
            warn_if_missing_feature(root, "notify", "notification");
            add_notification(name, root)?;
        }
        AddKind::Middleware => add_middleware(name, root)?,
        AddKind::Request => add_request(name, root)?,
        AddKind::Policy => add_policy(name, root)?,
        AddKind::Resource => add_resource(name, root)?,
        AddKind::Factory => add_factory(name, root)?,
        AddKind::Seeder => add_seeder(name, root)?,
        AddKind::Module => add_module(name, root)?,
        AddKind::Command => add_command(name, root)?,
        AddKind::Contract => add_contract(name, root)?,
        AddKind::Channel => {
            warn_if_missing_feature(root, "notify", "channel");
            add_channel(name, root)?;
        }
    }
    Ok(())
}

fn warn_if_missing_feature(root: &Path, feature: &str, kind: &str) {
    let Ok(toml) = fs::read_to_string(root.join("Cargo.toml")) else {
        return;
    };
    let Some(dep_line) = toml
        .lines()
        .map(str::trim)
        .find(|l| !l.starts_with('#') && (l.starts_with("syathir =") || l.starts_with("syathir=")))
    else {
        return;
    };
    if !dep_line.contains("default-features = false")
        && !dep_line.contains("default-features=false")
    {
        return;
    }
    let has_preset_with_feature = matches!(feature, "queue" | "event" | "seeder")
        && (dep_line.contains("\"api-slim\"")
            || dep_line.contains("\"api-full\"")
            || dep_line.contains("\"fullstack\"")
            || dep_line.contains("\"full\""))
        || (matches!(feature, "mail" | "notify")
            && (dep_line.contains("\"api-full\"")
                || dep_line.contains("\"fullstack\"")
                || dep_line.contains("\"full\"")));
    if !has_preset_with_feature && !dep_line.contains(&format!("\"{feature}\"")) {
        eprintln!(
            "\x1b[33m! Warning: Cargo.toml uses `default-features = false` without `{feature}`. Enable `\"{feature}\"` in `syathir` features to compile `{kind}`.\x1b[0m"
        );
    }
}

pub(crate) fn resolve_target_dir(
    name: &str,
    default_subpath: &str,
    root: &Path,
) -> (PathBuf, String) {
    if let Some((module, item_name)) = name.split_once(['/', ':', '\\']) {
        let mod_slug = to_snake(module.trim());
        let item_slug = item_name.trim();
        (
            root.join("src/modules").join(mod_slug),
            item_slug.to_string(),
        )
    } else {
        (root.join(default_subpath), name.to_string())
    }
}

/// Resolves `<module>/<Item>` into `src/modules/<module>/<layer>/` (promoting `<layer>.rs` to
/// `<layer>/mod.rs` if present to avoid Rust `E0761` file/dir conflicts), or falls back to flat mode.
fn resolve_layer_target(
    name: &str,
    layer: &str,
    flat_subpath: &str,
    root: &Path,
) -> Result<(PathBuf, String, Option<PathBuf>)> {
    if let Some((module, item_name)) = name.split_once(['/', ':', '\\']) {
        let mod_slug = to_snake(module.trim());
        let mod_dir = root.join("src/modules").join(mod_slug);
        let layer_dir = mod_dir.join(layer);
        let flat_layer_file = mod_dir.join(format!("{layer}.rs"));
        let layer_mod_file = layer_dir.join("mod.rs");

        fs::create_dir_all(&layer_dir)?;
        if flat_layer_file.exists() && !layer_mod_file.exists() {
            fs::rename(&flat_layer_file, &layer_mod_file)?;
        }
        Ok((
            layer_dir,
            item_name.trim().to_string(),
            Some(layer_mod_file),
        ))
    } else {
        Ok((root.join(flat_subpath), name.to_string(), None))
    }
}

fn ensure_submod_export(mod_file: Option<&Path>, file_stem: &str) -> Result<()> {
    let Some(path) = mod_file else {
        return Ok(());
    };
    let mut content = if path.exists() {
        fs::read_to_string(path)?
    } else {
        String::new()
    };
    let decl = format!("pub mod {file_stem};");
    if !content.lines().any(|line| line.trim() == decl) {
        if !content.is_empty() && !content.ends_with('\n') {
            content.push('\n');
        }
        content.push_str(&decl);
        content.push('\n');
        fs::write(path, content)?;
    }
    Ok(())
}

mod layers;
mod module;
mod split;

pub(crate) use layers::*;
pub(crate) use module::*;
pub(crate) use split::*;
