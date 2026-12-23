//! Command line: `serve`, `init` and `rotate-token`.

use clap::{Parser, Subcommand};

use crate::{
    config::{ConfigDir, Token},
    http,
};

/// Remote MCP endpoint for the agents running in Herdr.
#[derive(Debug, Parser)]
#[command(version)]
pub struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Run the server.
    Serve,
    /// Create the configuration folder and a token.
    Init,
    /// Replace the token; the old one stops working at once.
    RotateToken,
}

impl Cli {
    /// Runs the chosen command.
    ///
    /// # Errors
    ///
    /// When the command fails; the message is ready to show to the user.
    pub async fn run(self) -> anyhow::Result<()> {
        let config = ConfigDir::default_location()?;
        match self.command {
            Command::Serve => http::serve(config).await?,
            Command::Init => print_token(&config.init()?),
            Command::RotateToken => {
                print_token(&config.rotate_token()?);
                println!("\nThe old token no longer works.");
            }
        }
        Ok(())
    }
}

/// Shows the token as each client needs it.
fn print_token(token: &Token) {
    let token = token.reveal();
    println!("Paste this into each client. It is shown only now.\n");
    println!("Claude Code, in the server's entry of the MCP configuration:");
    println!("  \"headers\": {{ \"Authorization\": \"Bearer {token}\" }}\n");
    println!("Claude app, as a request header of the custom connector:");
    println!("  authorization: Bearer {token}");
}
