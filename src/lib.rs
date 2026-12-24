//! Model Context Protocol server for Herdr.
#![forbid(unsafe_code)]

pub mod cli;
pub mod config;
pub mod control;
pub mod herdr;
pub mod http;
pub mod logging;
pub mod mcp;
pub mod names;
pub mod nvim;
pub mod oauth;
pub mod speech;

pub use mcp::Parrot;
