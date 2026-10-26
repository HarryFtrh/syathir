#![forbid(unsafe_code)]

#[path = "../main.rs"]
mod cli_main;

fn main() -> anyhow::Result<()> {
    cli_main::main()
}
