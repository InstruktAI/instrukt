//! T3 WebSocket RPC transport, token issuance/revocation, and command dispatch.
use std::net::TcpStream;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use instrukt_core::config::Env;
use instrukt_core::home::Home;
use instrukt_core::process::{Finished, Invocation, ProcessError};
use instrukt_runtime::DispatchError::{self, AfterFrame, BeforeFrame, BeforeWrite};
use instrukt_runtime::{RuntimeError, TurnFile};
use serde::Deserialize;
use serde_json::json;
use tungstenite::stream::MaybeTlsStream;
use tungstenite::{Message, client::IntoClientRequest};

use super::_links::Linked;
use super::{
    Issuing, REVOKE_TIMEOUT, ReadTokenLease, TIMEOUT, TOKEN_LIFETIME, refused, server_endpoint,
};

const RPC_REQUEST_ID: &str = "instrukt-readiness";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CommandFailure {
    Launch,
    Timeout,
    Io,
    Exit,
}

impl CommandFailure {
    fn as_str(self) -> &'static str {
        match self {
            Self::Launch => "launch",
            Self::Timeout => "timeout",
            Self::Io => "io",
            Self::Exit => "exit",
        }
    }

    pub(super) fn of(self, operation: &'static str) -> RuntimeError {
        RuntimeError::Unavailable {
            cause: instrukt_runtime::NativeCause::CommandFailed {
                operation,
                category: self.as_str(),
            },
        }
    }
}

fn command_failure(error: ProcessError) -> CommandFailure {
    match error {
        ProcessError::Spawn { .. } => CommandFailure::Launch,
        ProcessError::Timeout { .. } => CommandFailure::Timeout,
        ProcessError::Io { .. } => CommandFailure::Io,
    }
}

fn command_output(outcome: Result<Finished, ProcessError>) -> Result<String, CommandFailure> {
    match outcome {
        Ok(out) if out.success => Ok(out.stdout),
        Ok(_) => Err(CommandFailure::Exit),
        Err(error) => Err(command_failure(error)),
    }
}

fn command_within(
    args: &[&str],
    operation: &'static str,
    timeout: Duration,
) -> Result<String, CommandFailure> {
    command_output(Invocation::program("t3", args).run(timeout)).inspect_err(|failure| {
        tracing::warn!(
            event = "t3_readiness_command_failed",
            operation,
            category = failure.as_str()
        );
    })
}

/// What a T3 token says of itself.
#[derive(Deserialize)]
struct Claims {
    v: u64,
    kind: String,
    sid: String,
}

fn claims(payload: &str) -> Option<Claims> {
    let bytes = URL_SAFE_NO_PAD.decode(payload).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// The identity of the sign-in `token` belongs to.
pub(super) fn sign_in_of(token: &str) -> Option<String> {
    let claims = claims(token.split_once('.')?.0)?;
    (!claims.sid.is_empty()).then_some(claims.sid)
}

pub(crate) struct Token {
    pub(crate) secret: String,
    session: String,
    revoked: AtomicBool,
}

impl Token {
    pub(super) fn issue() -> Result<Self, RuntimeError> {
        Self::issue_scoped(
            &Issuing::default(),
            "orchestration:read",
            "instrukt-readiness",
        )
    }

    pub(super) fn issue_scoped(
        issuing: &Issuing,
        scope: &str,
        label: &str,
    ) -> Result<Self, RuntimeError> {
        Self::issue_scoped_within(issuing, scope, label, TIMEOUT)
    }

    pub(super) fn issue_scoped_within(
        issuing: &Issuing,
        scope: &str,
        label: &str,
        timeout: Duration,
    ) -> Result<Self, RuntimeError> {
        Self::issue_with_scopes(issuing, &[scope], label, timeout)
    }

    pub(super) fn issue_with_scopes(
        issuing: &Issuing,
        scopes: &[&str],
        label: &str,
        timeout: Duration,
    ) -> Result<Self, RuntimeError> {
        let operation = if scopes == ["orchestration:read"] {
            "cannot issue read-scoped token"
        } else if scopes == ["source-control:write"] {
            "cannot issue source-control-scoped token"
        } else {
            "cannot issue operate-scoped token"
        };
        let mut args = vec!["auth", "session", "issue"];
        for scope in scopes {
            args.extend(["--scope", scope]);
        }
        args.extend(["--ttl", TOKEN_LIFETIME, "--token-only", "--label", label]);
        let secret = issuing
            .attempt(operation, || command_within(&args, operation, timeout))?
            .trim()
            .to_owned();
        let (payload, signature) = secret
            .split_once('.')
            .ok_or_else(|| refused("unrecognized issued token envelope"))?;
        if signature.is_empty() || signature.contains('.') {
            return Err(refused("unrecognized issued token envelope"));
        }
        let claims = claims(payload).ok_or_else(|| {
                refused(
                    "unrecognized issued token payload; short-lived session may require manual revocation",
                )
            })?;
        if claims.sid.is_empty() {
            return Err(refused("issued token has no revocable session identity"));
        }
        let issued = Self {
            secret,
            session: claims.sid,
            revoked: AtomicBool::new(false),
        };
        if !matches!(claims.v, 1 | 2) || claims.kind != "session" {
            issued.revoke()?;
            return Err(refused("unrecognized issued token payload"));
        }
        Ok(issued)
    }

    /// Runs one synchronous revoke attempt, marking the token revoked BEFORE
    /// invoking the subprocess so `Drop` never attempts a second revoke.
    fn revoke_with_timeout(&self, timeout: Duration) -> Result<(), RuntimeError> {
        if self.revoked.swap(true, Ordering::SeqCst) {
            return Ok(());
        }
        let operation = "cannot revoke readiness session";
        command_within(
            &["auth", "session", "revoke", "--", &self.session],
            operation,
            timeout,
        )
        .map(|_| ())
        .map_err(|failure| failure.of(operation))
    }

    pub(super) fn revoke(&self) -> Result<(), RuntimeError> {
        self.revoke_with_timeout(TIMEOUT)
    }

    pub(super) fn revoke_quick(&self) -> Result<(), RuntimeError> {
        self.revoke_with_timeout(REVOKE_TIMEOUT)
    }
}

impl Drop for Token {
    fn drop(&mut self) {
        if self.revoke_quick().is_err() {
            tracing::error!(
                event = "readiness_token_cleanup_failed",
                message = "readiness session revocation failed; its five-minute TTL remains"
            );
        }
    }
}

struct FrameStream {
    stream: TcpStream,
    written: usize,
}

impl std::io::Read for FrameStream {
    fn read(&mut self, bytes: &mut [u8]) -> std::io::Result<usize> {
        std::io::Read::read(&mut self.stream, bytes)
    }
}

impl std::io::Write for FrameStream {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let written = std::io::Write::write(&mut self.stream, bytes)?;
        self.written += written;
        Ok(written)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        std::io::Write::flush(&mut self.stream)
    }
}

/// The TCP side of `socket`, below its encryption if it has any.
fn frames(socket: &mut Socket) -> Result<&mut FrameStream, RuntimeError> {
    match socket.get_mut() {
        MaybeTlsStream::Plain(stream) => Ok(stream),
        MaybeTlsStream::Rustls(stream) => Ok(stream.get_mut()),
        _ => Err(refused("unrecognized server transport")),
    }
}

pub(crate) enum RpcFailure {
    Unauthorized(RuntimeError),
    /// T3 returned a complete non-`Success` `Exit` frame (answered refusal/error;
    /// nothing was claimed, so pending uploads may be deleted immediately).
    ServerExit(RuntimeError),
    Dispatch(DispatchError),
}

impl RpcFailure {
    pub(crate) fn into_dispatch(self) -> DispatchError {
        match self {
            Self::Unauthorized(err) => BeforeFrame(err),
            Self::ServerExit(err) => AfterFrame(err),
            Self::Dispatch(err) => err,
        }
    }
}

pub(super) enum AttachmentsPlacement {
    TopLevel,
    InitialMessage,
}

/// Whose server an operation reaches, and how its token is issued.
#[derive(Clone, Copy)]
pub(crate) struct Access<'a> {
    pub(crate) home: &'a Home,
    pub(crate) env: &'a Env,
    pub(crate) issuing: &'a Issuing,
    /// The linked computer the operation is for, if it is not for this one.
    pub(crate) linked: Option<&'a Arc<Linked>>,
}

impl<'a> Access<'a> {
    /// This computer's own server.
    pub(crate) fn here(home: &'a Home, env: &'a Env, issuing: &'a Issuing) -> Self {
        Self {
            home,
            env,
            issuing,
            linked: None,
        }
    }

    /// The server, with a token for one operation there.
    pub(crate) fn admit(self, scope: &str, label: &str) -> Result<Admission, RuntimeError> {
        if let Some(linked) = self.linked {
            return Ok(Admission {
                endpoint: linked.endpoint.clone(),
                token: AdmittedToken::Linked(Arc::clone(linked)),
            });
        }
        Ok(Admission {
            endpoint: server_endpoint(self.home, self.env)?,
            token: AdmittedToken::Issued(Token::issue_scoped(self.issuing, scope, label)?),
        })
    }
}

/// A server, and the token one operation uses there.
pub(crate) struct Admission {
    pub(crate) endpoint: url::Url,
    token: AdmittedToken,
}

enum AdmittedToken {
    /// Issued for this operation alone.
    Issued(Token),
    /// The sign-in kept for a linked computer.
    Linked(Arc<Linked>),
}

impl Admission {
    pub(crate) fn secret(&self) -> &str {
        match &self.token {
            AdmittedToken::Issued(token) => &token.secret,
            AdmittedToken::Linked(linked) => &linked.secret,
        }
    }

    pub(crate) fn call(
        &self,
        tag: &str,
        operation: &str,
        payload: serde_json::Value,
        timeout: Duration,
        before_write: &mut (dyn FnMut() -> Result<(), RuntimeError> + Send),
    ) -> Result<serde_json::Value, RpcFailure> {
        let secret = self.secret();
        let answer = rpc_within(
            &self.endpoint,
            secret,
            tag,
            operation,
            payload,
            timeout,
            before_write,
        );
        if let (Err(RpcFailure::Unauthorized(_)), AdmittedToken::Linked(linked)) =
            (&answer, &self.token)
        {
            linked.retire();
        }
        answer
    }

    /// Ends what was issued for this operation.
    pub(crate) fn finish(self, cleanup_event: &'static str) {
        if let AdmittedToken::Issued(token) = self.token
            && let Err(error) = token.revoke_quick()
        {
            tracing::warn!(event = cleanup_event, %error);
        }
    }
}

pub(super) struct OperateRpc<'a> {
    pub(super) access: Access<'a>,
    pub(super) token_label: &'a str,
    pub(super) rpc_tag: &'static str,
    pub(super) operation: &'a str,
    pub(super) placement: AttachmentsPlacement,
    pub(super) cleanup_event: &'static str,
}

pub(super) enum OperateOutcome {
    PreRpc(RuntimeError),
    Rpc(Result<serde_json::Value, RpcFailure>),
}

pub(super) fn operate_rpc_with_files(
    spec: OperateRpc<'_>,
    mut payload: serde_json::Value,
    files: &[TurnFile],
    before_write: &mut (dyn FnMut() -> Result<(), RuntimeError> + Send),
) -> OperateOutcome {
    if let Err(error) = crate::_t3_attachments::validate_turn_files(files) {
        return OperateOutcome::PreRpc(error);
    }
    let admission = match spec.access.admit("orchestration:operate", spec.token_label) {
        Ok(admission) => admission,
        Err(error) => return OperateOutcome::PreRpc(error),
    };
    let uploaded = if files.is_empty() {
        Vec::new()
    } else {
        match crate::_t3_attachments::upload_all(&admission.endpoint, admission.secret(), files) {
            Ok(uploaded) => {
                let items = serde_json::Value::Array(
                    uploaded
                        .iter()
                        .map(crate::_t3_attachments::UploadedAttachment::to_chat_attachment_json)
                        .collect(),
                );
                match spec.placement {
                    AttachmentsPlacement::TopLevel => payload["attachments"] = items,
                    AttachmentsPlacement::InitialMessage => {
                        payload["initialMessage"]["attachments"] = items;
                    }
                }
                uploaded
            }
            Err(error) => {
                admission.finish(spec.cleanup_event);
                return OperateOutcome::PreRpc(error);
            }
        }
    };
    let timeout = crate::_t3_attachments::attachment_command_timeout(files.len());
    let rpc_result = admission.call(spec.rpc_tag, spec.operation, payload, timeout, before_write);
    if !uploaded.is_empty() && crate::_t3_attachments::should_delete_uploads(&rpc_result) {
        crate::_t3_attachments::delete_best_effort(
            &admission.endpoint,
            admission.secret(),
            &uploaded,
        );
    }
    admission.finish(spec.cleanup_event);
    OperateOutcome::Rpc(rpc_result)
}

pub(crate) fn dispatch(
    access: Access<'_>,
    label: &str,
    operation: &str,
    payload: serde_json::Value,
    files: &[TurnFile],
    before_write: &mut (dyn FnMut() -> Result<(), RuntimeError> + Send),
) -> Result<(), DispatchError> {
    let rpc_result = match operate_rpc_with_files(
        OperateRpc {
            access,
            token_label: label,
            rpc_tag: "orchestration.dispatchCommand",
            operation,
            placement: AttachmentsPlacement::TopLevel,
            cleanup_event: "t3_dispatch_token_cleanup_failed",
        },
        payload,
        files,
        before_write,
    ) {
        OperateOutcome::PreRpc(error) => return Err(BeforeFrame(error)),
        OperateOutcome::Rpc(result) => result,
    };
    rpc_result
        .map_err(RpcFailure::into_dispatch)
        .and_then(|value| {
            value["sequence"]
                .as_u64()
                .map(|_| ())
                .ok_or_else(|| AfterFrame(refused("invalid dispatch receipt")))
        })
}

/// Calls `orchestration.getThreadProjection` over the sign-in at a linked computer, a held
/// `ReadTokenLease` (in long-lived mode) or a short-lived one-shot `orchestration:read` token,
/// issue and read bounded to `timeout` and its revocation bounded apart.
pub(crate) fn get_thread_projection(
    access: Access<'_>,
    lease: Option<&ReadTokenLease>,
    thread_id: &str,
    timeout: Duration,
) -> Result<serde_json::Value, RuntimeError> {
    read_rpc_with_lease(
        access,
        lease,
        NativeRead {
            tag: "orchestration.getThreadProjection",
            operation: "thread projection",
            payload: json!({ "threadId": thread_id }),
            timeout,
        },
    )
}

struct NativeRead {
    tag: &'static str,
    operation: &'static str,
    payload: serde_json::Value,
    timeout: Duration,
}

/// Calls `orchestration.getThreadFamily` over a held `ReadTokenLease` (in long-lived mode)
/// or a short-lived one-shot `orchestration:read` token, issue and read bounded to
/// `timeout` and its revocation bounded apart.
pub(crate) fn get_thread_family(
    home: &Home,
    env: &Env,
    lease: Option<&ReadTokenLease>,
    thread: &str,
    timeout: Duration,
) -> Result<serde_json::Value, RuntimeError> {
    read_rpc_with_lease(
        Access::here(home, env, &Issuing::default()),
        lease,
        NativeRead {
            tag: "orchestration.getThreadFamily",
            operation: "thread family",
            payload: json!({ "threadId": thread }),
            timeout,
        },
    )
}

enum ReadSessionAuth<'a> {
    Lease(&'a ReadTokenLease),
    OneShot(Token),
    Linked(Arc<Linked>),
}

/// A bounded read session that reuses one `ReadTokenLease` (in long-lived mode)
/// or one short-lived `orchestration:read` token (in one-shot mode) across a
/// correlated `getThreadProjection` + `getThreadFamily` observation and any
/// bounded split-snapshot re-read.
pub(crate) struct ReadSession<'a> {
    endpoint: url::Url,
    auth: ReadSessionAuth<'a>,
    deadline: Instant,
}

impl<'a> ReadSession<'a> {
    pub(crate) fn open(
        access: Access<'_>,
        lease: Option<&'a ReadTokenLease>,
        timeout: Duration,
    ) -> Result<Self, RuntimeError> {
        let deadline = Instant::now() + timeout;
        if let Some(linked) = access.linked {
            return Ok(Self {
                endpoint: linked.endpoint.clone(),
                auth: ReadSessionAuth::Linked(Arc::clone(linked)),
                deadline,
            });
        }
        let endpoint = server_endpoint(access.home, access.env)?;
        let auth = match lease {
            Some(lease) => ReadSessionAuth::Lease(lease),
            None => ReadSessionAuth::OneShot(Token::issue_scoped_within(
                &Issuing::default(),
                "orchestration:read",
                "instrukt-thread-read",
                timeout,
            )?),
        };
        Ok(Self {
            endpoint,
            auth,
            deadline,
        })
    }

    pub(crate) fn has_budget(&self) -> bool {
        Instant::now() < self.deadline
    }

    fn call_rpc(
        &self,
        tag: &'static str,
        operation: &'static str,
        payload: serde_json::Value,
    ) -> Result<serde_json::Value, RuntimeError> {
        let now = Instant::now();
        if now >= self.deadline {
            return Err(RuntimeError::Observation(format!(
                "timed out before reading T3 {operation}"
            )));
        }
        let remaining = self
            .deadline
            .saturating_duration_since(now)
            .max(Duration::from_millis(200));
        match &self.auth {
            ReadSessionAuth::Lease(lease) => {
                let token = lease.get_or_issue(remaining)?;
                match rpc_within(
                    &self.endpoint,
                    &token.secret,
                    tag,
                    operation,
                    payload.clone(),
                    remaining,
                    &mut || Ok(()),
                ) {
                    Ok(value) => Ok(value),
                    Err(RpcFailure::Unauthorized(_)) => {
                        lease.invalidate_if_matching(&token.secret);
                        let fresh_remaining = self
                            .deadline
                            .saturating_duration_since(Instant::now())
                            .max(Duration::from_millis(200));
                        let fresh = lease.get_or_issue(fresh_remaining)?;
                        rpc_within(
                            &self.endpoint,
                            &fresh.secret,
                            tag,
                            operation,
                            payload,
                            fresh_remaining,
                            &mut || Ok(()),
                        )
                        .map_err(|err| err.into_dispatch().into_inner())
                    }
                    Err(err) => Err(err.into_dispatch().into_inner()),
                }
            }
            ReadSessionAuth::OneShot(token) => rpc_within(
                &self.endpoint,
                &token.secret,
                tag,
                operation,
                payload,
                remaining,
                &mut || Ok(()),
            )
            .map_err(|err| err.into_dispatch().into_inner()),
            ReadSessionAuth::Linked(linked) => rpc_within(
                &self.endpoint,
                &linked.secret,
                tag,
                operation,
                payload,
                remaining,
                &mut || Ok(()),
            )
            .map_err(|err| {
                if matches!(err, RpcFailure::Unauthorized(_)) {
                    linked.retire();
                }
                err.into_dispatch().into_inner()
            }),
        }
    }

    pub(crate) fn get_thread_projection(
        &self,
        thread_id: &str,
    ) -> Result<serde_json::Value, RuntimeError> {
        self.call_rpc(
            "orchestration.getThreadProjection",
            "thread projection",
            json!({ "threadId": thread_id }),
        )
    }

    pub(crate) fn get_thread_family(
        &self,
        thread_id: &str,
    ) -> Result<serde_json::Value, RuntimeError> {
        self.call_rpc(
            "orchestration.getThreadFamily",
            "thread family",
            json!({ "threadId": thread_id }),
        )
    }
}

impl Drop for ReadSession<'_> {
    fn drop(&mut self) {
        if let ReadSessionAuth::OneShot(token) = &self.auth
            && let Err(error) = token.revoke_quick()
        {
            tracing::warn!(event = "t3_thread_read_token_cleanup_failed", %error);
        }
    }
}

fn read_rpc_with_lease(
    access: Access<'_>,
    lease: Option<&ReadTokenLease>,
    request: NativeRead,
) -> Result<serde_json::Value, RuntimeError> {
    let session = ReadSession::open(access, lease, request.timeout)?;
    session.call_rpc(request.tag, request.operation, request.payload)
}

fn decode_rpc_exit_error(
    tag: &str,
    operation: &str,
    payload: &serde_json::Value,
    exit: &serde_json::Value,
) -> RuntimeError {
    if matches!(
        tag,
        "orchestration.dispatchCommand"
            | "orchestration.launchThread"
            | "orchestration.getThreadProjection"
            | "orchestration.getThreadFamily"
            | "attachments.createUploadUrl"
            | "attachments.delete"
            | "projectClone.start"
            | "projectClone.retry"
    ) {
        let detail = exit
            .pointer("/cause/0/error/detail")
            .and_then(serde_json::Value::as_str)
            .or_else(|| {
                exit.pointer("/cause/0/error/message")
                    .and_then(serde_json::Value::as_str)
            })
            .or_else(|| {
                exit.pointer("/cause/0/defect/message")
                    .and_then(serde_json::Value::as_str)
            })
            .unwrap_or("T3 refused the WebSocket dispatch");
        // Schema.Defect serializes nested native errors by name and cause,
        // while the outer RPC error retains its tagged schema and identities.
        for cause in std::iter::successors(
            exit.pointer("/cause/0/error")
                .or_else(|| exit.pointer("/cause/0/defect")),
            |cause| cause.get("cause"),
        ) {
            let error_tag = cause
                .get("_tag")
                .or_else(|| cause.get("name"))
                .and_then(serde_json::Value::as_str);
            if error_tag == Some("ProjectionStoreThreadNotFoundError") {
                let thread_id = exit
                    .pointer("/cause/0/error/threadId")
                    .and_then(serde_json::Value::as_str)
                    .or_else(|| payload.get("threadId").and_then(serde_json::Value::as_str))
                    .unwrap_or_default()
                    .to_owned();
                return RuntimeError::ThreadNotFound { thread_id };
            }
            if error_tag == Some("OrchestratorCommandPreviouslyRejectedError") {
                let command_id = exit
                    .pointer("/cause/0/error/commandId")
                    .and_then(serde_json::Value::as_str)
                    .or_else(|| payload.get("commandId").and_then(serde_json::Value::as_str))
                    .unwrap_or_default()
                    .to_owned();
                return RuntimeError::CommandPreviouslyRejected {
                    command_id,
                    detail: detail.into(),
                };
            }
            if error_tag == Some("EnvironmentAuthorizationError") {
                return refused("the server refused authorization for this operation");
            }
            if matches!(
                error_tag,
                Some("AttachmentClaimError" | "ParseError" | "SchemaError")
            ) {
                return RuntimeError::Refused(detail.into());
            }
        }
        return RuntimeError::Failed {
            runtime: "t3".into(),
            operation: operation.into(),
            detail: detail.into(),
        };
    }
    refused("unrecognized or refused snapshot response")
}

type Socket = tungstenite::WebSocket<MaybeTlsStream<FrameStream>>;

/// Opens the server's WebSocket with `token`, bounded by `timeout`.
fn open_socket(endpoint: &url::Url, token: &str, timeout: Duration) -> Result<Socket, RpcFailure> {
    // A linked computer's server is reached encrypted, this one's never.
    let (unresolved, unreachable) = if endpoint.scheme() == "wss" {
        (
            "cannot resolve the linked computer's address",
            "cannot connect to the linked computer",
        )
    } else {
        (
            "cannot resolve local server address",
            "cannot connect to local server",
        )
    };
    let addresses = endpoint
        .socket_addrs(|| None)
        .map_err(|_| RpcFailure::Dispatch(BeforeFrame(refused(unresolved))))?;
    let deadline = Instant::now() + timeout;
    let mut connected = None;
    for address in addresses {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        if let Ok(stream) = TcpStream::connect_timeout(&address, remaining) {
            connected = Some(stream);
            break;
        }
    }
    let stream =
        connected.ok_or_else(|| RpcFailure::Dispatch(BeforeFrame(refused(unreachable))))?;
    stream
        .set_read_timeout(Some(timeout))
        .and_then(|()| stream.set_write_timeout(Some(timeout)))
        .map_err(|_| {
            RpcFailure::Dispatch(BeforeFrame(refused("cannot bound readiness transport")))
        })?;
    let mut request = endpoint.as_str().into_client_request().map_err(|_| {
        RpcFailure::Dispatch(BeforeFrame(refused("invalid readiness upgrade request")))
    })?;
    request.headers_mut().insert(
        "Authorization",
        format!("Bearer {token}").parse().map_err(|_| {
            RpcFailure::Dispatch(BeforeFrame(refused("invalid issued bearer token")))
        })?,
    );
    if endpoint.scheme() == "wss" {
        instrukt_outside::http::ensure_crypto_provider();
    }
    let (mut socket, _) = tungstenite::client_tls(request, FrameStream { stream, written: 0 })
        .map_err(|err| {
            let unauthorized = matches!(
                err,
                tungstenite::handshake::HandshakeError::Failure(tungstenite::Error::Http(ref resp))
                    if resp.status().as_u16() == 401
            );
            let error = refused("WebSocket upgrade refused or protocol version unsupported");
            if unauthorized {
                RpcFailure::Unauthorized(error)
            } else {
                RpcFailure::Dispatch(BeforeFrame(error))
            }
        })?;
    socket.set_config(|config| {
        config.max_message_size = Some(8 * 1024 * 1024);
        config.max_frame_size = Some(8 * 1024 * 1024);
    });
    Ok(socket)
}

pub(crate) fn rpc_within(
    endpoint: &url::Url,
    token: &str,
    tag: &str,
    operation: &str,
    payload: serde_json::Value,
    timeout: Duration,
    before_write: &mut (dyn FnMut() -> Result<(), RuntimeError> + Send),
) -> Result<serde_json::Value, RpcFailure> {
    let deadline = Instant::now() + timeout;
    let mut socket = open_socket(endpoint, token, timeout)?;
    let frame = json!({
        "_tag": "Request",
        "id": RPC_REQUEST_ID,
        "tag": tag,
        "payload": &payload,
        "headers": []
    })
    .to_string();
    before_write().map_err(|err| RpcFailure::Dispatch(BeforeWrite(err)))?;
    let before = |error| RpcFailure::Dispatch(BeforeFrame(error));
    let after = |error| RpcFailure::Dispatch(AfterFrame(error));
    frames(&mut socket).map_err(before)?.written = 0;
    if socket.send(Message::Text(frame.into())).is_err() {
        let error = refused("RPC request write failed");
        let written = frames(&mut socket).map_err(after)?.written;
        return Err(RpcFailure::Dispatch(if written != 0 {
            AfterFrame(error)
        } else {
            BeforeFrame(error)
        }));
    }
    for _ in 0..32 {
        frames(&mut socket)
            .map_err(after)?
            .stream
            .set_read_timeout(Some(
                deadline
                    .saturating_duration_since(Instant::now())
                    .max(Duration::from_millis(1)),
            ))
            .map_err(|_| RpcFailure::Dispatch(AfterFrame(refused("cannot bound snapshot read"))))?;
        let message = socket.read().map_err(|_| {
            RpcFailure::Dispatch(AfterFrame(refused("snapshot response failed or timed out")))
        })?;
        let Message::Text(text) = message else {
            if matches!(message, Message::Ping(_) | Message::Pong(_)) {
                continue;
            }
            return Err(RpcFailure::Dispatch(AfterFrame(refused(
                "unexpected snapshot frame",
            ))));
        };
        let value: serde_json::Value = serde_json::from_str(&text)
            .map_err(|_| RpcFailure::Dispatch(AfterFrame(refused("unrecognized RPC response"))))?;
        let frames = if let Some(frames) = value.as_array() {
            frames.clone()
        } else {
            vec![value]
        };
        for frame in frames {
            if frame["_tag"] == "Ping" {
                socket
                    .send(Message::Text(json!({"_tag":"Pong"}).to_string().into()))
                    .map_err(|_| {
                        RpcFailure::Dispatch(AfterFrame(refused("RPC keepalive failed")))
                    })?;
                continue;
            }
            if frame["_tag"] != "Exit" || frame["requestId"] != RPC_REQUEST_ID {
                return Err(RpcFailure::Dispatch(AfterFrame(refused(
                    "unrecognized RPC response",
                ))));
            }
            let _ = socket.close(None);
            if frame["exit"]["_tag"] == "Success" {
                return Ok(frame["exit"]["value"].clone());
            }
            return Err(RpcFailure::ServerExit(decode_rpc_exit_error(
                tag,
                operation,
                &payload,
                &frame["exit"],
            )));
        }
    }
    Err(RpcFailure::Dispatch(AfterFrame(refused(
        "RPC response did not complete",
    ))))
}

/// How long one read of a stream waits before it looks whether to go on.
const STREAM_POLL: Duration = Duration::from_millis(500);

/// Calls a streaming RPC and hands `item` every value it sends, for as long as
/// `open` holds. A stream the server ends is an error.
pub(crate) fn stream_while(
    endpoint: &url::Url,
    token: &str,
    tag: &str,
    payload: &serde_json::Value,
    open: &dyn Fn() -> bool,
    item: &mut dyn FnMut(&serde_json::Value) -> Result<(), RuntimeError>,
) -> Result<(), RpcFailure> {
    stream_while_polling(endpoint, token, tag, payload, open, &mut |event| {
        if let Some(value) = event {
            item(value)?;
        }
        Ok(())
    })
}

/// Calls a streaming RPC like [`stream_while`], passing `Some(value)` for each
/// streamed item and `None` each time a bounded socket read times out while the
/// stream remains open.
pub(crate) fn stream_while_polling(
    endpoint: &url::Url,
    token: &str,
    tag: &str,
    payload: &serde_json::Value,
    open: &dyn Fn() -> bool,
    on_event: &mut dyn FnMut(Option<&serde_json::Value>) -> Result<(), RuntimeError>,
) -> Result<(), RpcFailure> {
    let broken = |cause: &'static str| RpcFailure::Dispatch(AfterFrame(refused(cause)));
    let mut socket = open_socket(endpoint, token, TIMEOUT)?;
    let send = |socket: &mut Socket, frame: serde_json::Value| {
        socket
            .send(Message::Text(frame.to_string().into()))
            .map_err(|_| broken("RPC stream write failed"))
    };
    send(
        &mut socket,
        json!({"_tag":"Request","id":RPC_REQUEST_ID,"tag":tag,"payload":payload,"headers":[]}),
    )?;
    frames(&mut socket)
        .map_err(|error| RpcFailure::Dispatch(AfterFrame(error)))?
        .stream
        .set_read_timeout(Some(STREAM_POLL))
        .map_err(|_| broken("cannot bound stream reads"))?;
    while open() {
        let message = match socket.read() {
            Ok(message) => message,
            Err(tungstenite::Error::Io(error))
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                on_event(None).map_err(|error| RpcFailure::Dispatch(AfterFrame(error)))?;
                continue;
            }
            Err(_) => return Err(broken("RPC stream broke off")),
        };
        let text = match message {
            Message::Text(text) => text,
            Message::Ping(_) | Message::Pong(_) => continue,
            _ => return Err(broken("unexpected stream frame")),
        };
        let value: serde_json::Value =
            serde_json::from_str(&text).map_err(|_| broken("unrecognized RPC stream frame"))?;
        let frames = match value {
            serde_json::Value::Array(frames) => frames,
            frame => vec![frame],
        };
        for frame in frames {
            match frame["_tag"].as_str() {
                Some("Ping") => send(&mut socket, json!({"_tag":"Pong"}))?,
                // Sent unasked while nothing else is, to keep the stream open.
                Some("Pong") => {}
                Some("Chunk") if frame["requestId"] == RPC_REQUEST_ID => {
                    // The server sends the next chunk once this one is taken.
                    send(
                        &mut socket,
                        json!({"_tag":"Ack","requestId":RPC_REQUEST_ID}),
                    )?;
                    for value in frame["values"].as_array().into_iter().flatten() {
                        on_event(Some(value))
                            .map_err(|error| RpcFailure::Dispatch(AfterFrame(error)))?;
                    }
                }
                Some("Exit") => return Err(broken("the server ended the stream")),
                _ => return Err(broken("unrecognized RPC stream frame")),
            }
        }
    }
    let _ = socket.close(None);
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::io;
    use std::time::Duration;

    use instrukt_core::process::{Finished, ProcessError};
    use instrukt_runtime::RuntimeError;
    use serde_json::json;

    use super::{CommandFailure, command_output, decode_rpc_exit_error};

    #[test]
    fn decode_rpc_exit_error_classifies_attachment_claim_error_as_refused() {
        let claim_exit = json!({
            "_tag": "Failure",
            "cause": [{
                "_tag": "Fail",
                "error": {
                    "_tag": "AttachmentClaimError",
                    "message": "Total image attachments exceed 80 MiB"
                }
            }]
        });
        assert!(matches!(
            decode_rpc_exit_error(
                "orchestration.dispatchCommand",
                "send",
                &json!({}),
                &claim_exit,
            ),
            RuntimeError::Refused(_)
        ));
    }

    #[test]
    fn decode_rpc_exit_error_classifies_parse_error_defect_as_refused() {
        let parse_exit = json!({
            "_tag": "Failure",
            "cause": [{
                "_tag": "Defect",
                "defect": {
                    "_tag": "ParseError",
                    "message": "name must be non-empty"
                }
            }]
        });
        assert!(matches!(
            decode_rpc_exit_error(
                "attachments.createUploadUrl",
                "upload",
                &json!({}),
                &parse_exit,
            ),
            RuntimeError::Refused(_)
        ));
    }

    #[test]
    fn decode_rpc_exit_error_classifies_delete_failure_as_failed_cleanup() {
        let delete_err = json!({
            "_tag": "Failure",
            "cause": [{
                "_tag": "Fail",
                "error": {
                    "message": "pending attachment missing"
                }
            }]
        });
        assert!(matches!(
            decode_rpc_exit_error(
                "attachments.delete",
                "attachment cleanup",
                &json!({}),
                &delete_err,
            ),
            RuntimeError::Failed { operation, .. } if operation == "attachment cleanup"
        ));
    }

    #[test]
    fn missing_projection_is_recognized_through_the_native_defect_chain() {
        let error = decode_rpc_exit_error(
            "orchestration.getThreadProjection",
            "thread projection",
            &json!({"threadId":"thr-1"}),
            &json!({"_tag":"Failure","cause":[{"_tag":"Fail","error":{
                "_tag":"OrchestrationV2GetThreadProjectionError","threadId":"thr-1","message":"Failed to load projection",
                "cause":{"name":"OrchestratorProjectionError","message":"Failed to load projection",
                    "cause":{"name":"ProjectionStoreThreadNotFoundError","message":"Projection does not exist"}}
            }}]}),
        );
        assert!(
            matches!(error, RuntimeError::ThreadNotFound { ref thread_id } if thread_id == "thr-1")
        );
    }

    #[test]
    fn rejected_command_is_recognized_through_the_native_dispatch_wrapper() {
        let error = decode_rpc_exit_error(
            "orchestration.dispatchCommand",
            "send",
            &json!({"commandId":"cmd-9"}),
            &json!({"_tag":"Failure","cause":[{"_tag":"Fail","error":{
                "_tag":"OrchestrationV2DispatchCommandError","commandId":"cmd-9","commandType":"message.dispatch",
                "detail":"previously rejected","message":"previously rejected",
                "cause":{"name":"OrchestratorCommandPreviouslyRejectedError","message":"Command was previously rejected"}
            }}]}),
        );
        assert!(
            matches!(error, RuntimeError::CommandPreviouslyRejected { ref command_id, ref detail } if command_id == "cmd-9" && !detail.is_empty())
        );
    }

    #[test]
    fn a_projection_read_error_is_not_absence_even_when_its_message_mentions_missing_data() {
        let error = decode_rpc_exit_error(
            "orchestration.getThreadProjection",
            "thread projection",
            &json!({"threadId":"thr-1"}),
            &json!({"_tag":"Failure","cause":[{"_tag":"Fail","error":{
                "_tag":"OrchestrationV2GetThreadProjectionError","threadId":"thr-1","message":"Failed to load projection",
                "cause":{"name":"OrchestratorProjectionError",
                    "cause":{"name":"ProjectionStoreReadError","message":"ProjectionStoreThreadNotFoundError"}}
            }}]}),
        );
        assert!(matches!(error, RuntimeError::Failed { .. }));
    }

    #[test]
    fn command_failure_categories_preserve_safe_classification() {
        assert_eq!(
            command_output(Err(ProcessError::Spawn {
                program: "t3".into(),
                source: io::Error::new(io::ErrorKind::NotFound, "private detail"),
            })),
            Err(CommandFailure::Launch)
        );
        assert_eq!(
            command_output(Err(ProcessError::Timeout {
                program: "t3".into(),
                timeout: Duration::from_secs(10),
            })),
            Err(CommandFailure::Timeout)
        );
        assert_eq!(
            command_output(Err(ProcessError::Io {
                program: "t3".into(),
                source: io::Error::other("private detail"),
            })),
            Err(CommandFailure::Io)
        );
        assert_eq!(
            command_output(Ok(Finished {
                success: false,
                stdout: "private stdout".into(),
                stderr: "private stderr".into(),
            })),
            Err(CommandFailure::Exit)
        );
    }
}
