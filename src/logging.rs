//! Log output: what is shown, and what never can be.

use tracing::{Subscriber, level_filters::LevelFilter};
use tracing_subscriber::{
    EnvFilter, Layer,
    filter::{FilterExt, Targets},
    fmt::MakeWriter,
    layer::SubscriberExt,
    util::SubscriberInitExt,
};

/// Crates that log headers or message bodies below `WARN`.
const CAPPED: [&str; 10] = [
    "rmcp",
    "hyper",
    "hyper_util",
    "hyper_rustls",
    "h2",
    "reqwest",
    "rustls",
    "axum",
    "tower",
    "tower_http",
];

/// Logs to stderr, with the level from `RUST_LOG` (default `info`).
pub fn init() {
    let directives = std::env::var("RUST_LOG").unwrap_or_default();
    subscriber(&directives, std::io::stderr).init();
}

/// What [`init`] installs, with explicit `RUST_LOG` directives and output.
pub fn subscriber(
    directives: &str,
    writer: impl for<'w> MakeWriter<'w> + Send + Sync + 'static,
) -> impl Subscriber + Send + Sync {
    let from_env = EnvFilter::builder()
        .with_default_directive(LevelFilter::INFO.into())
        .parse_lossy(directives);
    tracing_subscriber::registry().with(layer(from_env, writer))
}

/// An event must pass both filters. Capping inside the `EnvFilter` would not
/// hold: it applies the most specific directive, so `rmcp::transport=trace`
/// from the user would beat a built-in `rmcp=warn`.
fn layer<S>(
    from_env: EnvFilter,
    writer: impl for<'w> MakeWriter<'w> + Send + Sync + 'static,
) -> impl Layer<S>
where
    S: Subscriber + for<'a> tracing_subscriber::registry::LookupSpan<'a>,
{
    let cap = Targets::new()
        .with_default(LevelFilter::TRACE)
        .with_targets(CAPPED.map(|target| (target, LevelFilter::WARN)));
    tracing_subscriber::fmt::layer()
        .with_writer(writer)
        .with_ansi(false)
        .with_filter(from_env.and(cap))
}
