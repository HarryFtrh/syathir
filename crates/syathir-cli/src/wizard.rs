//! Interactive terminal wizard for `syathir new`.
//!
//! Provides an ergonomic setup prompt for developers configuring
//! frontend engines, mobile clients, and reverse proxy profiles.

use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use anyhow::Result;

pub struct WizardConfig {
    pub name: String,
    pub path: PathBuf,
    pub frontend: String,
    pub proxy: String,
    pub flutter: bool,
}

/// Run the interactive CLI wizard prompting for project options.
pub fn prompt_wizard(default_name: Option<&str>, default_path: &Path) -> Result<WizardConfig> {
    let stdin = io::stdin();
    let mut reader = stdin.lock();
    let mut stdout = io::stdout();

    println!("\x1b[1;36m=====================================================\x1b[0m");
    println!("\x1b[1;36m   Syathir Framework — Interactive Project Wizard   \x1b[0m");
    println!("\x1b[1;36m=====================================================\x1b[0m\n");

    // 1. Project Name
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

    // 2. Frontend Framework
    println!("\n\x1b[1;32m? Select Frontend Stack:\x1b[0m");
    println!("  1) Svelte 5 Runes (Recommended — high-performance compiled UI)");
    println!("  2) Vue 3 (Composition API + Inertia.js v2)");
    println!("  3) React 18 (TypeScript + Inertia.js v2)");
    println!("  4) Headless API Only (No frontend bundle)");
    print!("Choice [1]: ");
    stdout.flush()?;
    let mut fe_input = String::new();
    reader.read_line(&mut fe_input)?;
    let frontend = match fe_input.trim() {
        "2" => "vue",
        "3" => "react",
        "4" => "none",
        _ => "svelte",
    }
    .to_string();

    // 3. Mobile Client (Flutter)
    println!("\n\x1b[1;32m? Scaffold Flutter / Dart Mobile Client?\x1b[0m");
    println!("  1) No (Web / API only)");
    println!("  2) Yes (Scaffold mobile/lib with Dart models, Bearer Auth service, and M3 screens)");
    print!("Choice [1]: ");
    stdout.flush()?;
    let mut mobile_input = String::new();
    reader.read_line(&mut mobile_input)?;
    let flutter = mobile_input.trim() == "2";

    // 4. Reverse Proxy Profile
    println!("\n\x1b[1;32m? Select Production Reverse Proxy Manifest:\x1b[0m");
    println!("  1) Cloudflare Pingora (Rust-native high-throughput proxy)");
    println!("  2) Caddy 2 (Automatic Let's Encrypt HTTPS)");
    println!("  3) Nginx");
    println!("  4) Traefik");
    print!("Choice [1]: ");
    stdout.flush()?;
    let mut proxy_input = String::new();
    reader.read_line(&mut proxy_input)?;
    let proxy = match proxy_input.trim() {
        "2" => "caddy",
        "3" => "nginx",
        "4" => "traefik",
        _ => "pingora",
    }
    .to_string();

    println!("\n\x1b[1;34m--> Configuring `{final_name}` with {frontend} frontend, proxy: {proxy}...\x1b[0m\n");

    Ok(WizardConfig {
        name: final_name,
        path: default_path.to_path_buf(),
        frontend,
        proxy,
        flutter,
    })
}
