use anyhow::Result;
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};

pub struct WizardConfig {
    pub name: String,
    pub path: PathBuf,
    pub frontend: String,
    pub flutter: bool,
}

pub fn prompt_wizard(default_name: Option<&str>, default_path: &Path) -> Result<WizardConfig> {
    let stdin = io::stdin();
    let mut reader = stdin.lock();
    let mut stdout = io::stdout();

    println!("\x1b[1;36m=====================================================\x1b[0m");
    println!("\x1b[1;36m   Syathir Framework — Interactive Project Wizard   \x1b[0m");
    println!("\x1b[1;36m=====================================================\x1b[0m\n");

    let fallback_name = default_name.unwrap_or("my_app");
    print!("\x1b[1;32m? Project Name\x1b[0m [{fallback_name}]: ");
    stdout.flush()?;
    let mut name_input = String::new();
    reader.read_line(&mut name_input)?;
    let name = name_input.trim();
    let final_name = if name.is_empty() {
        fallback_name.to_string()
    } else {
        name.to_string()
    };

    println!("\n\x1b[1;32m? Select Frontend Stack:\x1b[0m");
    println!("  1) Vue 3 (Recommended — Composition API + Inertia.js v2)");
    println!("  2) Svelte 5 Runes (high-performance compiled UI)");
    println!("  3) React 18 (TypeScript + Inertia.js v2)");
    println!("  4) Headless API Only (No frontend bundle)");
    print!("Choice [1]: ");
    stdout.flush()?;
    let mut fe_input = String::new();
    reader.read_line(&mut fe_input)?;
    let frontend = match fe_input.trim() {
        "2" => "svelte",
        "3" => "react",
        "4" => "none",
        _ => "vue",
    }
    .to_string();

    println!("\n\x1b[1;32m? Scaffold Flutter / Dart Mobile Client?\x1b[0m");
    println!("  1) No (Web / API only)");
    println!(
        "  2) Yes (Scaffold mobile/lib with Dart models, Bearer Auth service, and M3 screens)"
    );
    print!("Choice [1]: ");
    stdout.flush()?;
    let mut mobile_input = String::new();
    reader.read_line(&mut mobile_input)?;
    let flutter = mobile_input.trim() == "2";

    println!("\n\x1b[1;34m--> Configuring `{final_name}` with {frontend} frontend...\x1b[0m\n");

    Ok(WizardConfig {
        name: final_name,
        path: default_path.to_path_buf(),
        frontend,
        flutter,
    })
}
