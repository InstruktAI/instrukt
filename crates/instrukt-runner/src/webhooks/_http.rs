//! The receiver's HTTP/1.1 side: its connections, and the requests and answers
//! on them.
//!
//! A connection takes its next request only after one that declared its body's
//! length and had that body read to the end. After any other request the answer
//! is the last one on its connection, and what the sender still sends is read
//! and discarded, so that the answer arrives.

use std::convert::Infallible;
use std::future::poll_fn;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use http::header::{CONNECTION, CONTENT_TYPE, EXPECT, HeaderName, HeaderValue};
use http::request::Parts;
use http::{Method, Response, StatusCode};
use http_body_util::{BodyExt as _, Full, LengthLimitError, Limited};
use hyper::body::{Body, Bytes, Incoming};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper_util::rt::{TokioIo, TokioTimer};
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _};
use tokio::net::TcpListener;
use tokio::sync::{Semaphore, oneshot, watch};
use tokio::task::JoinSet;

/// How long an open connection may take to send the whole head of its next
/// request. One clock covers the wait for the request and its head, so it
/// outlasts the time the usual edges (cloudflared, Traefik, nginx, Caddy) keep
/// an unused connection: the edge closes it, and never sends a delivery on one
/// that is just being closed here.
const NEXT_REQUEST_DEADLINE: Duration = Duration::from_secs(150);

/// How long a body may take on the routes that set no time of their own. The
/// largest one passes at 1.5 Mbit/s, while a provider has long given up on its
/// answer.
pub(super) const BODY_DEADLINE: Duration = Duration::from_secs(30);

/// How long the rest of an unread body is read after its answer: a sender that
/// writes its whole request before it reads finds the answer within this time.
const REST_DEADLINE: Duration = Duration::from_secs(10);

/// Open connections at a time; further ones wait on the listening socket, and
/// an answer given while every place is taken ends its connection for them.
/// Few enough to leave files and NATS connections their share of the 256
/// descriptors a launchd job starts with.
const MAX_CONNECTIONS: usize = 160;

/// One answer: plain text unless its headers name another type.
pub(super) struct Reply {
    pub(super) status: u16,
    pub(super) body: String,
    pub(super) headers: Vec<(&'static str, &'static str)>,
}

impl Reply {
    pub(super) fn plain(status: u16, body: impl Into<String>) -> Self {
        Self {
            status,
            body: body.into(),
            headers: Vec::new(),
        }
    }

    fn into_response(self) -> Response<Full<Bytes>> {
        let mut response = Response::new(Full::new(Bytes::from(self.body)));
        *response.status_mut() =
            StatusCode::from_u16(self.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        let headers = response.headers_mut();
        headers.insert(
            CONTENT_TYPE,
            HeaderValue::from_static("text/plain; charset=UTF-8"),
        );
        for (name, value) in self.headers {
            if let Ok(name) = HeaderName::from_bytes(name.as_bytes()) {
                headers.insert(name, HeaderValue::from_static(value));
            }
        }
        response
    }
}

/// Why a body is not taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum BodyRefusal {
    TooLarge,
    Unreadable,
    TimedOut,
}

/// A request and the way back to its sender. Dropped unanswered, it is
/// answered `500`.
pub(super) struct Request {
    head: Parts,
    url: String,
    body: Incoming,
    /// As [`LastRequest::in_full`], so far.
    in_full: bool,
    answer: oneshot::Sender<(Reply, LastRequest)>,
}

impl Request {
    pub(super) fn method(&self) -> &Method {
        &self.head.method
    }

    /// The request's target as it was sent.
    pub(super) fn url(&self) -> &str {
        &self.url
    }

    /// Every header line, in text: a request with another header is refused
    /// before it becomes one of these.
    pub(super) fn headers(&self) -> impl Iterator<Item = (&str, &str)> {
        self.head
            .headers
            .iter()
            .filter_map(|(name, value)| Some((name.as_str(), value.to_str().ok()?)))
    }

    /// The header `name`, unless it is missing or repeated.
    pub(super) fn header(&self, name: &str) -> Option<String> {
        let mut values = self.head.headers.get_all(name).iter();
        let value = values.next()?.to_str().ok()?.to_owned();
        values.next().is_none().then_some(value)
    }

    /// The length the request declares; a body sent in pieces declares none.
    pub(super) fn body_length(&self) -> Option<usize> {
        usize::try_from(self.body.size_hint().exact()?).ok()
    }

    /// The whole body, as long as no more than `max` bytes of it arrive and the
    /// last one does within `limit`.
    pub(super) async fn read_body(
        &mut self,
        max: usize,
        limit: Duration,
    ) -> Result<Bytes, BodyRefusal> {
        let declared = self.body_length();
        if declared.is_some_and(|length| length > max) {
            return Err(BodyRefusal::TooLarge);
        }
        let bytes = read_within(&mut self.body, max, limit).await?;
        // hyper shows a body sent in pieces alike whether or not its request
        // declared a length too, after which RFC 9112 (6.3) ends a connection.
        self.in_full = declared.is_some();
        Ok(bytes)
    }

    /// Answers the sender. `unsent_event` is logged when the answer cannot be
    /// written although the sender is still there.
    pub(super) fn respond(self, reply: Reply, unsent_event: &'static str) {
        let last = LastRequest {
            in_full: self.in_full,
            unsent_event: Some(unsent_event),
        };
        if self.answer.send((reply, last)).is_err() {
            tracing::debug!(event = "webhook_sender_gone");
        }
    }
}

async fn read_within<B>(body: B, max: usize, limit: Duration) -> Result<Bytes, BodyRefusal>
where
    B: Body,
    B::Error: Into<Box<dyn std::error::Error + Send + Sync>>,
{
    match tokio::time::timeout(limit, Limited::new(body, max).collect()).await {
        Ok(Ok(collected)) => Ok(collected.to_bytes()),
        Ok(Err(error)) if error.is::<LengthLimitError>() => Err(BodyRefusal::TooLarge),
        Ok(Err(_)) => Err(BodyRefusal::Unreadable),
        Err(_) => Err(BodyRefusal::TimedOut),
    }
}

/// Takes each request off its connection; it returns without waiting for the
/// answer.
pub(super) type Dispatch = Arc<dyn Fn(Request) + Send + Sync>;

/// The receiver's open connections.
pub(super) struct Connections {
    dispatch: Dispatch,
    free: Arc<Semaphore>,
    open: JoinSet<()>,
    stopping: watch::Sender<bool>,
}

impl Connections {
    pub(super) fn new(dispatch: Dispatch) -> Self {
        Self {
            dispatch,
            free: Arc::new(Semaphore::new(MAX_CONNECTIONS)),
            open: JoinSet::new(),
            stopping: watch::Sender::new(false),
        }
    }

    /// Takes connections from `listener` until it fails.
    pub(super) async fn accept_from(&mut self, listener: &TcpListener) -> std::io::Error {
        use std::io::ErrorKind::{ConnectionAborted, ConnectionReset};
        loop {
            while self.open.try_join_next().is_some() {}
            let Ok(permit) = Arc::clone(&self.free).acquire_owned().await else {
                return std::io::Error::other("the receiver takes no more connections");
            };
            match listener.accept().await {
                Ok((stream, _)) => {
                    let dispatch = Arc::clone(&self.dispatch);
                    let free = Arc::clone(&self.free);
                    let stopping = self.stopping.subscribe();
                    self.open.spawn(async move {
                        let _permit = permit;
                        converse(stream, dispatch, free, stopping).await;
                    });
                }
                // The sender left before its turn.
                Err(error) if matches!(error.kind(), ConnectionAborted | ConnectionReset) => {}
                Err(error) => return error,
            }
        }
    }

    /// Lets no connection take another request; the ones being handled are
    /// still answered.
    pub(super) fn take_no_more(&self) {
        self.stopping.send_replace(true);
    }

    /// Waits until the last answers are sent, for as long as the rest of a
    /// request may still be read.
    pub(super) async fn finish(mut self) {
        let sent = async { while self.open.join_next().await.is_some() {} };
        if tokio::time::timeout(REST_DEADLINE, sent).await.is_err() {
            tracing::warn!(
                event = "webhook_connections_cut_off",
                open = self.open.len()
            );
        }
    }
}

/// What the end of a connection has to know of its last request.
struct LastRequest {
    /// Whether the next request starts right after what was read of it.
    in_full: bool,
    /// Logged when its answer cannot be written.
    unsent_event: Option<&'static str>,
}

/// Serves one connection to its end.
async fn converse<S: AsyncRead + AsyncWrite + Unpin>(
    stream: S,
    dispatch: Dispatch,
    free: Arc<Semaphore>,
    mut stopping: watch::Receiver<bool>,
) {
    let last = Arc::new(Mutex::new(LastRequest {
        in_full: true,
        unsent_event: None,
    }));
    let service = service_fn({
        let last = Arc::clone(&last);
        move |request| {
            let (dispatch, free, last) =
                (Arc::clone(&dispatch), Arc::clone(&free), Arc::clone(&last));
            Box::pin(async move {
                let (mut response, ended) = answer(request, dispatch).await;
                if !ended.in_full || free.available_permits() == 0 {
                    response
                        .headers_mut()
                        .insert(CONNECTION, HeaderValue::from_static("close"));
                }
                *last.lock().unwrap_or_else(PoisonError::into_inner) = ended;
                Ok::<_, Infallible>(response)
            })
        }
    });
    let mut builder = http1::Builder::new();
    builder
        .timer(TokioTimer::new())
        .header_read_timeout(NEXT_REQUEST_DEADLINE)
        // A sender may close its own side as soon as its request is written.
        .half_close(true);
    let mut connection = builder.serve_connection(TokioIo::new(stream), service);
    let mut told = false;
    let ended = loop {
        tokio::select! {
            // First what has arrived: a request here is not turned away.
            biased;
            ended = poll_fn(|cx| connection.poll_without_shutdown(cx)) => break ended,
            _ = stopping.wait_for(|stop| *stop), if !told => {
                told = true;
                Pin::new(&mut connection).graceful_shutdown();
            }
        }
    };
    let (in_full, unsent_event) = {
        let last = last.lock().unwrap_or_else(PoisonError::into_inner);
        (last.in_full, last.unsent_event)
    };
    let mut unread_rest = !in_full;
    if let Err(error) = ended {
        unread_rest |= error.is_parse();
        match unsent_event {
            Some(event) if failed_writing(&error) => tracing::warn!(event, %error),
            _ => tracing::debug!(event = "webhook_connection_ended", %error),
        }
    }
    if unread_rest {
        discard_rest(connection.into_parts().io.into_inner()).await;
    }
}

/// Whether an answer failed for another reason than its sender having left.
fn failed_writing(error: &hyper::Error) -> bool {
    use std::io::ErrorKind::{
        BrokenPipe, ConnectionAborted, ConnectionRefused, ConnectionReset, NotConnected,
    };
    std::error::Error::source(error)
        .and_then(|source| source.downcast_ref::<std::io::Error>())
        .is_some_and(|io| {
            !matches!(
                io.kind(),
                BrokenPipe | ConnectionAborted | ConnectionRefused | ConnectionReset | NotConnected
            )
        })
}

/// Ends the connection from this side and reads on until the sender does too.
/// Closing it with bytes unread would take the answer back from a sender that
/// has not read it yet.
async fn discard_rest(mut stream: impl AsyncRead + AsyncWrite + Unpin) {
    if stream.shutdown().await.is_err() {
        return;
    }
    let mut rest = vec![0; 16 * 1024];
    let read = async { while matches!(stream.read(&mut rest).await, Ok(1..)) {} };
    if tokio::time::timeout(REST_DEADLINE, read).await.is_err() {
        tracing::debug!(event = "webhook_rest_unread");
    }
}

async fn answer(
    request: http::Request<Incoming>,
    dispatch: Dispatch,
) -> (Response<Full<Bytes>>, LastRequest) {
    let unhandled = |status| {
        let last = LastRequest {
            in_full: false,
            unsent_event: None,
        };
        (empty(status), last)
    };
    let (head, body) = request.into_parts();
    if let Some(status) = refused_head(&head) {
        return unhandled(status);
    }
    let (sender, answered) = oneshot::channel();
    dispatch(Request {
        url: head.uri.to_string(),
        head,
        in_full: body.is_end_stream(),
        body,
        answer: sender,
    });
    match answered.await {
        Ok((reply, last)) => (reply.into_response(), last),
        Err(_) => unhandled(StatusCode::INTERNAL_SERVER_ERROR),
    }
}

/// The status for a request no route sees: a header that is not text, or an
/// expectation this receiver does not know.
fn refused_head(head: &Parts) -> Option<StatusCode> {
    if head.headers.values().any(|value| value.to_str().is_err()) {
        return Some(StatusCode::BAD_REQUEST);
    }
    let known = |value: &HeaderValue| value.as_bytes().eq_ignore_ascii_case(b"100-continue");
    (!head.headers.get_all(EXPECT).iter().all(known)).then_some(StatusCode::EXPECTATION_FAILED)
}

fn empty(status: StatusCode) -> Response<Full<Bytes>> {
    let mut response = Response::new(Full::default());
    *response.status_mut() = status;
    response
}

#[cfg(test)]
mod tests {
    use futures_util::stream;
    use http_body_util::StreamBody;
    use hyper::body::Frame;
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    use super::{
        Arc, BodyRefusal, Bytes, Duration, Infallible, Reply, Request, Semaphore, converse,
        read_within, watch,
    };

    /// The answer to one request on a connection that leaves `free` places.
    async fn answered_with(free: usize) -> String {
        let (mut sender, receiver) = tokio::io::duplex(1024);
        let request = b"GET / HTTP/1.1\r\nHost: localhost\r\n\r\n";
        sender.write_all(request).await.expect("request sent");
        sender.shutdown().await.expect("request ended");
        let dispatch = Arc::new(|request: Request| {
            request.respond(Reply::plain(200, "here\n"), "unsent");
        });
        let places = Arc::new(Semaphore::new(free));
        converse(receiver, dispatch, places, watch::channel(false).1).await;
        let mut answer = String::new();
        let read = sender.read_to_string(&mut answer).await;
        read.expect("answer read");
        answer
    }

    #[tokio::test]
    async fn an_answer_ends_its_connection_when_others_wait_for_a_place() {
        let ends = |answer: String| answer.contains("connection: close\r\n");
        assert!(ends(answered_with(0).await));
        assert!(!ends(answered_with(1).await));
    }

    #[tokio::test]
    async fn a_body_that_stops_arriving_is_given_up() {
        let silent = StreamBody::new(stream::pending::<Result<Frame<Bytes>, Infallible>>());
        assert_eq!(
            read_within(silent, 8, Duration::ZERO).await,
            Err(BodyRefusal::TimedOut)
        );
    }

    #[tokio::test]
    async fn a_body_is_counted_as_it_arrives() {
        let pieces = |sizes: [usize; 2]| {
            StreamBody::new(stream::iter(sizes.map(|size| {
                Ok::<_, Infallible>(Frame::data(Bytes::from(vec![b'a'; size])))
            })))
        };
        let limit = Duration::from_secs(60);
        let whole = read_within(pieces([4, 4]), 8, limit).await;
        assert_eq!(whole.map(|bytes| bytes.len()), Ok(8));
        assert_eq!(
            read_within(pieces([4, 5]), 8, limit).await,
            Err(BodyRefusal::TooLarge)
        );
    }
}
