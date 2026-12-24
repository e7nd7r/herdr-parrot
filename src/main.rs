//! Binary entry point.
#![forbid(unsafe_code)]

use std::{path::Path, process::ExitCode};

use clap::Parser;
use herdr_parrot::{cli::Cli, logging};

#[tokio::main]
async fn main() -> ExitCode {
    let cli = Cli::parse();
    let log_file = cli.log_file().map(Path::to_owned);
    if let Err(e) = logging::init(log_file.as_deref()) {
        eprintln!("error: cannot write the log file: {e}");
        return ExitCode::FAILURE;
    }
    match cli.run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            // `{:#}` keeps the whole chain of causes on one line.
            eprintln!("error: {e:#}");
            if log_file.is_some() {
                // Whoever set a log file may not see stderr.
                tracing::error!("{e:#}");
            }
            ExitCode::FAILURE
        }
    }
}
