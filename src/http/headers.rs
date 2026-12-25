//! A limit on how long a client may take to send a request's headers.
//!
//! `axum::serve` has no such limit, so one client that stops halfway would hold
//! its connection forever. The limit runs from the first byte of a request, so
//! a connection a tunnel keeps open between requests is left alone.

use std::{
    io,
    net::SocketAddr,
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    task::{Context, Poll},
    time::Duration,
};

use axum::{
    extract::{ConnectInfo, Request, connect_info::Connected},
    middleware::Next,
    response::Response,
    serve::{IncomingStream, Listener},
};
use tokio::{
    io::{AsyncRead, AsyncWrite, ReadBuf},
    net::{TcpListener, TcpStream},
    sync::watch,
    time::{Sleep, sleep},
};

/// Accepts connections whose reads fail once headers take longer than `limit`.
/// Needs [`track_requests`] as the outermost layer.
pub(super) struct TimedListener {
    pub(super) listener: TcpListener,
    pub(super) limit: Duration,
    /// Every connection holds a copy, so the sender sees it closed once this
    /// listener and all its connections are gone.
    pub(super) open: watch::Receiver<()>,
}

impl Listener for TimedListener {
    type Io = TimedStream;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        let (stream, peer) = Listener::accept(&mut self.listener).await;
        let timed = TimedStream {
            stream,
            limit: self.limit,
            due: None,
            due_since: 0,
            progress: Progress::default(),
            _open: self.open.clone(),
        };
        (timed, peer)
    }

    fn local_addr(&self) -> io::Result<Self::Addr> {
        self.listener.local_addr()
    }
}

/// How often a request on this connection reached or left the router: odd while
/// one is being answered, even while headers are awaited.
#[derive(Debug, Clone, Default)]
struct Progress(Arc<AtomicUsize>);

impl Progress {
    fn advance(&self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }

    fn count(&self) -> usize {
        self.0.load(Ordering::SeqCst)
    }
}

/// The peer's address, with the link from its requests to its connection.
#[derive(Debug, Clone)]
pub(super) struct Peer {
    addr: SocketAddr,
    progress: Progress,
}

impl Connected<IncomingStream<'_, TimedListener>> for Peer {
    fn connect_info(stream: IncomingStream<'_, TimedListener>) -> Self {
        Self {
            addr: *stream.remote_addr(),
            progress: stream.io().progress.clone(),
        }
    }
}

/// Middleware: tells the connection when headers are complete and when the next
/// ones may come. Hands the peer's address on as plain connection info.
pub(super) async fn track_requests(
    ConnectInfo(peer): ConnectInfo<Peer>,
    mut request: Request,
    next: Next,
) -> Response {
    request.extensions_mut().insert(ConnectInfo(peer.addr));
    peer.progress.advance();
    let response = next.run(request).await;
    peer.progress.advance();
    response
}

/// A connection that fails when headers are overdue.
pub(super) struct TimedStream {
    stream: TcpStream,
    limit: Duration,
    /// Runs while headers are incomplete.
    due: Option<Pin<Box<Sleep>>>,
    /// The progress when `due` was last valid.
    due_since: usize,
    progress: Progress,
    _open: watch::Receiver<()>,
}

impl AsyncRead for TimedStream {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        let filled = buf.filled().len();
        let read = Pin::new(&mut this.stream).poll_read(cx, buf);

        // Reads need not happen while a request is answered, so a limit left
        // from its headers may only be noticed now.
        let progress = this.progress.count();
        if progress != this.due_since {
            this.due_since = progress;
            this.due = None;
        }
        if progress % 2 == 1 {
            return read;
        }
        if buf.filled().len() > filled && this.due.is_none() {
            this.due = Some(Box::pin(sleep(this.limit)));
        }
        // Checked after data arrives too: a byte now and then buys no time.
        let overdue = this
            .due
            .as_mut()
            .is_some_and(|due| due.as_mut().poll(cx).is_ready());
        if overdue {
            return Poll::Ready(Err(io::ErrorKind::TimedOut.into()));
        }
        read
    }
}

impl AsyncWrite for TimedStream {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.get_mut().stream).poll_write(cx, buf)
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().stream).poll_flush(cx)
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().stream).poll_shutdown(cx)
    }

    fn poll_write_vectored(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.get_mut().stream).poll_write_vectored(cx, bufs)
    }

    fn is_write_vectored(&self) -> bool {
        self.stream.is_write_vectored()
    }
}

#[cfg(test)]
mod tests {
    use axum::{Router, middleware, routing::get};
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        time::timeout,
    };

    use super::*;

    const LIMIT: Duration = Duration::from_millis(300);
    const PATIENCE: Duration = Duration::from_secs(10);
    const REQUEST: &[u8] = b"GET / HTTP/1.1\r\nHost: x\r\n\r\n";

    /// Connects to a server that takes twice the limit to answer.
    async fn connect() -> TcpStream {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let slow = |ConnectInfo(peer): ConnectInfo<SocketAddr>| async move {
            sleep(LIMIT * 2).await;
            format!("answered {}", peer.ip())
        };
        let app = Router::new()
            .route("/", get(slow))
            .layer(middleware::from_fn(track_requests))
            .into_make_service_with_connect_info::<Peer>();
        let listener = TimedListener {
            listener,
            limit: LIMIT,
            open: watch::channel(()).1,
        };
        tokio::spawn(async move { axum::serve(listener, app).await });
        TcpStream::connect(addr).await.unwrap()
    }

    async fn answer(stream: &mut TcpStream) -> String {
        let mut answer = String::new();
        while !answer.ends_with("answered 127.0.0.1") {
            let mut buf = [0; 1024];
            let read = timeout(PATIENCE, stream.read(&mut buf)).await.unwrap();
            let read = read.unwrap();
            assert!(read > 0, "closed after {answer:?}");
            answer += std::str::from_utf8(&buf[..read]).unwrap();
        }
        answer
    }

    async fn assert_closed(stream: &mut TcpStream) {
        let mut rest = Vec::new();
        // A reset counts as closed as well.
        let _ = timeout(PATIENCE, stream.read_to_end(&mut rest))
            .await
            .expect("the connection stayed open");
        assert!(rest.is_empty(), "{rest:?}");
    }

    #[tokio::test]
    async fn unfinished_headers_end_the_connection() {
        let mut stream = connect().await;
        stream.write_all(b"GET / HTTP/1.1\r\nHo").await.unwrap();
        assert_closed(&mut stream).await;
    }

    #[tokio::test]
    async fn sending_a_byte_now_and_then_buys_no_time() {
        let (mut reader, mut writer) = connect().await.into_split();
        writer.write_all(b"GET / HTTP/1.1\r\nHo").await.unwrap();
        let trickle = async {
            // Writing fails once the server has closed the connection.
            while writer.write_all(b"o").await.is_ok() {
                sleep(LIMIT / 10).await;
            }
        };
        let closed = async {
            let _ = reader.read_to_end(&mut Vec::new()).await;
        };
        timeout(PATIENCE, async {
            tokio::select! { () = trickle => {} () = closed => {} }
        })
        .await
        .expect("the connection stayed open");
    }

    #[tokio::test]
    async fn slow_answers_and_idle_connections_are_left_alone() {
        let mut stream = connect().await;
        sleep(LIMIT * 2).await;
        for _ in 0..2 {
            stream.write_all(REQUEST).await.unwrap();
            assert!(answer(&mut stream).await.starts_with("HTTP/1.1 200"));
            sleep(LIMIT * 2).await;
        }
        // The limit holds for later requests too.
        stream.write_all(b"GET / HT").await.unwrap();
        assert_closed(&mut stream).await;
    }
}
