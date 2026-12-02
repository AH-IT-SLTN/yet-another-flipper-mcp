//! flipper-mcp — an MCP server for the Flipper Zero (and Marauder) over USB
//! and Bluetooth LE, built on the FlipperHero RPC crates.

mod audit;
mod config;
mod connect;
mod generate;
mod http;
mod marauder;
mod openai;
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
    /// Run the MCP server over Streamable HTTP (POST /mcp).
    Http {
        /// Address to bind, e.g. 127.0.0.1:8000 (overrides config).
        #[arg(long)]
        bind: Option<String>,
    },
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
        Command::Http { bind } => {
            let addr = bind.unwrap_or_else(|| config.http.bind.clone());
            let token = config.http.token.clone();
            let tools = Tools::new(config);
            http::run(tools, addr, token).await
        }
        Command::ConfigCheck => {
            match config::source_path(cli.config.as_deref()) {
                Some(p) if p.exists() => println!("config file : {}", p.display()),
                Some(p) => println!("config file : {} (not found — using defaults)", p.display()),
                None => println!("config file : (none found — using defaults)"),
            }
            println!("transport   : {}", config.flipper.transport);
            println!("port        : {}", display(&config.flipper.port));
            println!("device      : {}", display(&config.flipper.device));
            println!("timeout     : {}s", config.flipper.timeout_secs);
            println!("marauder    : {}", config.marauder.enabled);
            println!("http bind   : {}", config.http.bind);
            println!(
                "http token  : {}",
                if config.http.token.is_empty() {
                    "(unset)"
                } else {
                    "(set)"
                }
            );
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
            match config.audit.resolved_path() {
                Some(p) => println!("audit log   : {}", p.display()),
                None => println!("audit log   : (disabled)"),
            }
            Ok(())
        }
        Command::Tools => {
            for d in tools::all_tool_defs() {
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
