//! flipper-mcp — an MCP server for the Flipper Zero (and Marauder) over USB
//! and Bluetooth LE, built on the FlipperHero RPC crates.

mod config;
mod connect;
mod safety;
mod server;
mod tools;

use std::path::PathBuf;

use clap::{Parser, Subcommand};

use crate::config::Config;
use crate::tools::Tools;

#[derive(Parser)]
#[command(name = "flipper-mcp", version, about)]
struct Cli {
    /// Path to the TOML config file (defaults to
    /// ~/.config/flipper-mcp/config.toml or $FLIPPER_MCP_CONFIG).
    #[arg(long, global = true)]
    config: Option<PathBuf>,

    /// Refuse any tool above Low risk (overrides config).
    #[arg(long, global = true)]
    read_only: bool,

    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Run the MCP server over stdio.
    Mcp,
    /// Print the effective configuration and exit.
    ConfigCheck,
    /// List the tools this server exposes, with their risk tiers.
    Tools,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    let mut config = Config::load(cli.config.as_deref())?;
    if cli.read_only {
        config.safety.read_only = true;
    }

    match cli.command {
        Command::Mcp => {
            let tools = Tools::new(config);
            server::run(tools).await
        }
        Command::ConfigCheck => {
            println!("transport   : {}", config.flipper.transport);
            println!("port        : {}", display(&config.flipper.port));
            println!("device      : {}", display(&config.flipper.device));
            println!("timeout     : {}s", config.flipper.timeout_secs);
            println!("marauder    : {}", config.marauder.enabled);
            println!("openai url  : {}", config.openai.base_url);
            println!("openai model: {}", config.openai.model);
            println!(
                "openai key  : {}",
                if config.openai.api_key.is_empty() {
                    "(unset)"
                } else {
                    "(set)"
                }
            );
            println!("read_only   : {}", config.safety.read_only);
            println!("allow_high  : {}", config.safety.allow_high);
            println!("allow_crit  : {}", config.safety.allow_critical);
            Ok(())
        }
        Command::Tools => {
            for d in tools::tool_defs() {
                println!("{:<22} [{}]  {}", d.name, d.risk.label(), d.description);
            }
            Ok(())
        }
    }
}

fn display(s: &str) -> &str {
    if s.is_empty() {
        "(auto)"
    } else {
        s
    }
}
