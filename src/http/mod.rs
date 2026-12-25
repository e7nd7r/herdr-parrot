//! The HTTP endpoint: host guard, request log, then either the OAuth routes or
//! authentication and MCP.

mod auth;
mod guard;
mod headers;

use std::{
    io,
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::{Context, anyhow};
use axum::{
    Router,
    extract::{Request, connect_info::Connected},
    middleware,
    middleware::Next,
    response::Response,
    serve::IncomingStream,
};
use rmcp::transport::streamable_http_server::{
    StreamableHttpServerConfig, StreamableHttpService, session::local::LocalSessionManager,
};
use tokio::{
    net::TcpListener,
    signal::unix::{SignalKind, signal},
    sync::{oneshot, watch},
    task::JoinSet,
    time::timeout,
};

use crate::{
    Parrot,
    config::{ConfigDir, ConfigError, Settings},
    control::ControlSocket,
    herdr::HerdrClient,
    oauth::{
        OAuth, Outcome,
        access::ServerIdentity,
        cimd::ClientDocuments,
        state::{self, StateStore},
        unix_now,
    },
};
use guard::AllowedHosts;
use headers::{Peer, TimedListener, track_requests};

/// Longest text from a request shown in the log, in characters.
const MAX_LOGGED: usize = 200;
/// Longest a client may take to send a request's headers.
const HEADER_LIMIT: Duration = Duration::from_secs(10);
/// Longest wait for requests in flight once told to stop. Must stay below the
/// `ExitTimeOut` in the `LaunchAgent`, or launchd kills the process first.
const DRAIN_LIMIT: Duration = Duration::from_secs(5);

/// Checks the configuration, then serves until Ctrl-C, SIGTERM or a failure it
/// cannot recover from. Requests in flight then get [`DRAIN_LIMIT`] to finish.
///
/// # Errors
///
/// When the configuration is unsafe or unusable, the address is taken, or a
/// part of the server failed.
pub async fn serve(config: ConfigDir) -> anyhow::Result<()> {
    let folder = config.path();
    state::check_startup(folder)?;
    let settings = config.load_settings()?;
    let identity = ServerIdentity::from_public_url(&settings.public_origin()?);
    let store = StateStore::open(folder)?;
    let pruned = store.prune(unix_now())?;
    tracing::debug!(pruned, "expired refresh tokens dropped");
    let clients = ClientDocuments::new(settings.oauth_client_hosts.clone())?;
    let control = ControlSocket::bind(folder)?;
    let oauth = OAuth::new(store, identity, clients);

    let max_reply_bytes = u64::from(settings.herdr_max_reply_mb) * 1024 * 1024;
    let herdr = HerdrClient::from_env().with_max_reply_bytes(max_reply_bytes);
    let app = router(oauth.clone(), &settings, herdr)?;

    let listener = TcpListener::bind(settings.listen)
        .await
        .with_context(|| format!("cannot listen on {}", settings.listen))?;
    tracing::info!("listening on http://{}", listener.local_addr()?);
    let app = app.layer(middleware::from_fn(track_requests));
    let mut tasks = JoinSet::new();
    tasks.spawn(async {
        control.run(oauth).await;
        Ok(())
    });
    run::<Peer>(listener, app, tasks, told_to_stop()).await
}

/// Answers requests with `app` until `told_to_stop` ends or one of the server's
/// tasks does: `tasks`, and the one added here, which accepts connections.
/// `P` is what `app` learns about the peer.
async fn run<P>(
    listener: TcpListener,
    app: Router,
    mut tasks: JoinSet<io::Result<()>>,
    told_to_stop: impl Future<Output = ()>,
) -> anyhow::Result<()>
where
    P: for<'a> Connected<IncomingStream<'a, TimedListener>>,
{
    let (connections, open) = watch::channel(());
    let listener = TimedListener {
        listener,
        limit: HEADER_LIMIT,
        open,
    };
    let (stop, stopped) = oneshot::channel();
    let server = axum::serve(listener, app.into_make_service_with_connect_info::<P>())
        .with_graceful_shutdown(async {
            let _ = stopped.await;
        });
    // In a task of its own, a panic there does not cut off requests in flight.
    tasks.spawn(server.into_future());
    supervise(tasks, stop, &connections, told_to_stop).await
}

/// Waits until `told_to_stop` ends or one of `tasks` does, which none should.
/// Then it uses `stop`, and gives the connections [`DRAIN_LIMIT`] to end.
async fn supervise(
    mut tasks: JoinSet<io::Result<()>>,
    stop: oneshot::Sender<()>,
    connections: &watch::Sender<()>,
    told_to_stop: impl Future<Output = ()>,
) -> anyhow::Result<()> {
    let outcome = tokio::select! {
        () = told_to_stop => Ok(()),
        Some(ended) = tasks.join_next() => Err(match ended {
            Ok(Ok(())) => anyhow!("a task of the server ended"),
            Ok(Err(error)) => anyhow!("a task of the server failed: {error}"),
            Err(error) => anyhow!("a task of the server failed: {error}"),
        }),
    };
    if let Err(error) = &outcome {
        // Before the wait for requests in flight, during which the process may
        // still be killed.
        tracing::error!(%error, "cannot go on; stopping");
    }
    let _ = stop.send(());
    // Not the end of the accepting task: if it panicked, that came before the
    // end of its connections.
    if timeout(DRAIN_LIMIT, connections.closed()).await.is_err() {
        tracing::warn!("stopping with requests unfinished after {DRAIN_LIMIT:?}");
    }
    // Dropping the control socket's task closes and removes the socket.
    tasks.shutdown().await;
    outcome
}

/// The whole endpoint. Serve it with the peer's address as connection info,
/// which the sign-in limit needs.
///
/// # Errors
///
/// When a configured public host is not a hostname, or a folder not a folder.
pub fn router(
    oauth: OAuth,
    settings: &Settings,
    herdr: HerdrClient,
) -> Result<Router, ConfigError> {
    let allowed = AllowedHosts::new(settings.public_hosts()?);
    let parrot = Parrot::with_policy(
        herdr,
        Duration::from_secs(settings.tool_deadline_secs),
        settings.workspace_policy()?,
    );

    // Without sessions a restart never strands a client. The host list repeats
    // the guard's as a second line of defence.
    let mcp_config = StreamableHttpServerConfig::default()
        .with_legacy_session_mode(false)
        .with_json_response(true)
        .with_allowed_hosts(allowed.names());
    let mcp = StreamableHttpService::new(
        move || Ok(parrot.clone()),
        Arc::new(LocalSessionManager::default()),
        mcp_config,
    );

    // The last layer added runs first.
    Ok(Router::new()
        .route_service("/mcp", mcp)
        .route_layer(middleware::from_fn_with_state(
            oauth.clone(),
            auth::require_token,
        ))
        // Merged after the authentication layer, which covers only the routes
        // before it: signing in cannot require a token.
        .merge(oauth.routes())
        .layer(middleware::from_fn(log_request))
        .layer(middleware::from_fn_with_state(
            allowed,
            guard::check_host_and_origin,
        )))
}

/// One line per request. Headers, bodies and the query string stay out of it:
/// they can carry credentials.
async fn log_request(request: Request, next: Next) -> Response {
    let started = Instant::now();
    let method = logged(request.method().as_str().as_bytes());
    let path = logged(request.uri().path().as_bytes());
    let response = next.run(request).await;
    tracing::info!(
        %method,
        %path,
        status = response.status().as_u16(),
        duration_ms = started.elapsed().as_millis(),
        outcome = response.extensions().get::<Outcome>().map(|outcome| outcome.0),
        "request"
    );
    response
}

/// Text from a request as the log shows it: quoted, and cut after
/// [`MAX_LOGGED`] characters. Strangers choose it, so without a limit they could
/// flush everything else out of the log with few requests. The cut comes after
/// escaping, which makes some bytes four times as long.
fn logged(text: &[u8]) -> String {
    let mut escaped = text.escape_ascii().map(char::from);
    let mut shown: String = escaped.by_ref().take(MAX_LOGGED).collect();
    if escaped.next().is_some() {
        shown += "...[cut]";
    }
    format!("\"{shown}\"")
}

/// Ends on Ctrl-C, or on SIGTERM, which is how service managers stop a process.
async fn told_to_stop() {
    tokio::select! {
        () = received(SignalKind::interrupt()) => {}
        () = received(SignalKind::terminate()) => {}
    }
}

async fn received(kind: SignalKind) {
    match signal(kind) {
        Ok(mut signals) => {
            signals.recv().await;
        }
        Err(e) => {
            // Returning would stop the server; without the handler, the signal
            // still ends the process the default way.
            tracing::error!("cannot listen for signal {}: {e}", kind.as_raw_value());
            std::future::pending::<()>().await;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{
        cell::RefCell,
        future::pending,
        sync::{
            Once,
            atomic::{AtomicBool, Ordering},
        },
    };

    use axum::routing::get;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpStream,
        sync::Notify,
        time::sleep,
    };

    use super::*;

    thread_local! {
        static LOG: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
    }

    /// Collects what is logged on each thread. A test runs on one of its own,
    /// with the tasks it spawns.
    struct ThreadLog;

    impl io::Write for ThreadLog {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            LOG.with_borrow_mut(|log| log.extend_from_slice(bytes));
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    /// Makes [`errors_logged`] work. One subscriber serves the whole process:
    /// tracing remembers which messages nobody wants, and a subscriber per
    /// thread can miss some because of it.
    fn collect_log() {
        static SUBSCRIBER: Once = Once::new();
        SUBSCRIBER.call_once(|| {
            let subscriber = crate::logging::subscriber("", || ThreadLog);
            tracing::subscriber::set_global_default(subscriber).unwrap();
        });
    }

    /// The errors logged on this thread so far.
    fn errors_logged() -> Vec<String> {
        let text = LOG.with_borrow(|log| String::from_utf8(log.clone()).unwrap());
        let errors = text.lines().filter(|line| line.contains("ERROR"));
        errors.map(str::to_owned).collect()
    }

    /// Supervises `task` and a connection that takes `drain` to end once told
    /// to stop; returns the outcome and the seconds until it ended.
    async fn supervised(
        drain: Duration,
        task: impl Future<Output = ()> + Send + 'static,
        told_to_stop: impl Future<Output = ()>,
    ) -> (anyhow::Result<()>, u64) {
        collect_log();
        let (stop, stopped) = oneshot::channel();
        let (connections, open) = watch::channel(());
        tokio::spawn(async move {
            stopped.await.unwrap();
            sleep(drain).await;
            drop(open);
        });
        let mut tasks = JoinSet::new();
        tasks.spawn(async {
            task.await;
            Ok(())
        });
        let started = tokio::time::Instant::now();
        let outcome = supervise(tasks, stop, &connections, told_to_stop).await;
        (outcome, started.elapsed().as_secs())
    }

    #[tokio::test(start_paused = true)]
    async fn a_panic_in_a_task_ends_the_server_after_its_requests() {
        let two = Duration::from_secs(2);
        let task = async { panic!("expected by the test") };
        let (outcome, seconds) = supervised(two, task, pending()).await;
        let error = outcome.unwrap_err().to_string();
        assert!(error.contains("panicked"), "{error}");
        assert_eq!(seconds, 2);
    }

    #[tokio::test(start_paused = true)]
    async fn a_failure_is_logged_before_the_wait_for_requests() {
        let task = async { panic!("expected by the test") };
        let supervising = tokio::spawn(supervised(Duration::from_secs(2), task, pending()));
        sleep(Duration::from_secs(1)).await;
        assert!(!supervising.is_finished());
        let errors = errors_logged();
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(errors[0].contains("panicked"), "{errors:?}");
        assert!(supervising.await.unwrap().0.is_err());
    }

    #[tokio::test(start_paused = true)]
    async fn requests_get_a_limited_time_to_finish() {
        let hour = Duration::from_hours(1);
        let (outcome, seconds) = supervised(hour, pending(), async {}).await;
        assert!(outcome.is_ok());
        assert_eq!(seconds, DRAIN_LIMIT.as_secs());
    }

    /// Whether the next connection makes the accepting task panic.
    static ACCEPTING_PANICS: AtomicBool = AtomicBool::new(false);

    /// The peer of a connection, made by the task that accepts it.
    #[derive(Clone)]
    struct Fragile;

    impl Connected<IncomingStream<'_, TimedListener>> for Fragile {
        fn connect_info(_: IncomingStream<'_, TimedListener>) -> Self {
            assert!(
                !ACCEPTING_PANICS.load(Ordering::SeqCst),
                "expected by the test"
            );
            Self
        }
    }

    #[tokio::test]
    async fn a_panic_while_accepting_lets_the_requests_in_flight_finish() {
        const PATIENCE: Duration = Duration::from_secs(10);
        collect_log();
        let (arrived, answer) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
        let (arriving, answering) = (Arc::clone(&arrived), Arc::clone(&answer));
        let slow = async move || {
            arriving.notify_one();
            answering.notified().await;
            "answered"
        };
        let app = Router::new().route("/", get(slow));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let running = tokio::spawn(run::<Fragile>(listener, app, JoinSet::new(), pending()));

        let mut client = TcpStream::connect(addr).await.unwrap();
        let request = b"GET / HTTP/1.1\r\nHost: x\r\n\r\n";
        client.write_all(request).await.unwrap();
        timeout(PATIENCE, arrived.notified()).await.unwrap();

        ACCEPTING_PANICS.store(true, Ordering::SeqCst);
        let _refused = TcpStream::connect(addr).await.unwrap();
        timeout(PATIENCE, async {
            while errors_logged().is_empty() {
                sleep(Duration::from_millis(1)).await;
            }
        })
        .await
        .expect("the panic was not noticed");
        assert!(!running.is_finished());

        answer.notify_one();
        // Ends without the client closing it: the connection was told to stop.
        let mut reply = String::new();
        let read = client.read_to_string(&mut reply);
        timeout(PATIENCE, read).await.unwrap().unwrap();
        assert!(reply.ends_with("answered"), "{reply:?}");
        // Well before the limit.
        let outcome = timeout(DRAIN_LIMIT / 2, running).await.unwrap().unwrap();
        let error = outcome.unwrap_err().to_string();
        assert!(error.contains("panicked"), "{error}");
    }
}
