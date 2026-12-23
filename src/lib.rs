//! Model Context Protocol server for Herdr.
#![forbid(unsafe_code)]

pub mod cli;
pub mod config;
pub mod herdr;
pub mod http;
pub mod nvim;
pub mod server;

pub use server::Parrot;
