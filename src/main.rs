//! Binary entry point.
#![forbid(unsafe_code)]

use std::process::ExitCode;

use clap::Parser;
use herdr_parrot::{cli::Cli, logging};

#[tokio::main]
async fn main() -> ExitCode {
    logging::init();
    match Cli::parse().run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            // `{:#}` keeps the whole chain of causes on one line.
            eprintln!("error: {e:#}");
            ExitCode::FAILURE
        }
    }
}
