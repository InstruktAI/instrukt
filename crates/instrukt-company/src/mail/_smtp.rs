//! Direct async SMTP delivery over mandatory TLS (STARTTLS or implicit TLS)
//! backed by `lettre` (`project/instrukt/spec/feature/company/mail-delivery`).
//!
//! No local retry outbox, no plaintext fallback, and no raw provider response
//! text or credential material in diagnostics.

use std::error::Error as StdError;
use std::io::ErrorKind;

use instrukt_core::config::{EmailConfig, EmailTlsMode, parse_mailbox};
use instrukt_core::ids::ProjectSlug;
use instrukt_outside::CallKey;
use lettre::message::header::ContentType;
use lettre::message::{Mailbox, Message, MultiPart};
use lettre::transport::smtp::authentication::Credentials;
use lettre::transport::smtp::client::{Certificate, Tls, TlsParametersBuilder};
use lettre::transport::smtp::extension::ClientId;
use lettre::transport::smtp::response::Code;
use lettre::{AsyncSmtpTransport, AsyncTransport, Tokio1Executor};

use super::_templates::RenderedEmail;
use super::{MailContext, MailDelivery, MailError};

const SMTP_SERVICE_NAME: &str = "smtp";
const SMTP_CLIENT_HELLO_DOMAIN: &str = "instrukt.local";

fn smtp_code_number(code: Code) -> u16 {
    u16::from(code.severity as u8) * 100
        + u16::from(code.category as u8) * 10
        + u16::from(code.detail as u8)
}

fn find_io_error_kind(err: &dyn StdError) -> Option<ErrorKind> {
    let mut source = err.source();
    while let Some(current) = source {
        if let Some(io_err) = current.downcast_ref::<std::io::Error>() {
            return Some(io_err.kind());
        }
        source = current.source();
    }
    None
}

fn classify_smtp_error(host: &str, port: u16, err: &lettre::transport::smtp::Error) -> MailError {
    if err.is_timeout() {
        return MailError::Timeout {
            host: host.to_owned(),
            port,
        };
    }

    if err.is_tls() {
        return MailError::TlsFailed {
            host: host.to_owned(),
            port,
            detail: "TLS handshake or certificate/hostname verification failed".into(),
        };
    }

    if let Some(code) = err.status() {
        let numeric = smtp_code_number(code);
        if matches!(numeric, 530 | 534 | 535 | 538) {
            return MailError::AuthFailed {
                host: host.to_owned(),
                port,
                code: Some(numeric),
            };
        }
        return MailError::Rejected {
            host: host.to_owned(),
            port,
            code: numeric,
            transient: err.is_transient(),
        };
    }

    // Lettre reports a missing STARTTLS extension as a client error and
    // unexpected trailing data on STARTTLS as a response error.
    let rendered = err.to_string();
    if (err.is_client() || err.is_response()) && rendered.contains("STARTTLS") {
        return MailError::TlsFailed {
            host: host.to_owned(),
            port,
            detail: "SMTP relay refused or stripped required STARTTLS upgrade".into(),
        };
    }

    if let Some(kind) = find_io_error_kind(err) {
        match kind {
            ErrorKind::TimedOut => {
                return MailError::Timeout {
                    host: host.to_owned(),
                    port,
                };
            }
            // `tokio-rustls` wraps `rustls::Error` (untrusted CA, wrong hostname,
            // handshake alert, invalid TLS record) in `io::ErrorKind::InvalidData`,
            // which `lettre` forwards as `Kind::Connection`.
            ErrorKind::InvalidData => {
                return MailError::TlsFailed {
                    host: host.to_owned(),
                    port,
                    detail: "TLS handshake or certificate/hostname verification failed".into(),
                };
            }
            ErrorKind::UnexpectedEof
            | ErrorKind::ConnectionReset
            | ErrorKind::ConnectionAborted
            | ErrorKind::BrokenPipe => {
                return MailError::DeliveryUncertain {
                    host: host.to_owned(),
                    port,
                    detail: "SMTP connection closed before final relay acknowledgement; do not blindly assume delivery failed".into(),
                };
            }
            ErrorKind::ConnectionRefused | ErrorKind::AddrNotAvailable => {
                return MailError::ConnectionFailed {
                    host: host.to_owned(),
                    port,
                    detail: "could not establish TCP connection to SMTP relay".into(),
                };
            }
            _ => {}
        }
    }

    if err.is_response() {
        return MailError::DeliveryUncertain {
            host: host.to_owned(),
            port,
            detail: "SMTP relay returned an unreadable or truncated response".into(),
        };
    }

    MailError::ConnectionFailed {
        host: host.to_owned(),
        port,
        detail: "SMTP transport failed before relay acceptance".into(),
    }
}

fn build_message(
    from: Mailbox,
    to: Mailbox,
    reply_to: Option<Mailbox>,
    rendered: &RenderedEmail,
) -> Result<Message, MailError> {
    let mut builder = Message::builder()
        .from(from)
        .to(to)
        .subject(rendered.subject.clone());
    if let Some(reply_to) = reply_to {
        builder = builder.reply_to(reply_to);
    }

    let result = match rendered.html.as_ref() {
        Some(html) => builder.multipart(MultiPart::alternative_plain_html(
            rendered.text.clone(),
            html.clone(),
        )),
        None => builder
            .header(ContentType::TEXT_PLAIN)
            .body(rendered.text.clone()),
    };

    result.map_err(|err| MailError::InvalidInput {
        field: "message",
        detail: format!("failed to construct MIME message: {err}"),
    })
}

pub(super) async fn deliver(
    company: &ProjectSlug,
    config: &EmailConfig,
    to_raw: &str,
    rendered: RenderedEmail,
    ctx: &MailContext<'_>,
) -> Result<MailDelivery, MailError> {
    let to = parse_mailbox(to_raw).map_err(|detail| MailError::InvalidInput {
        field: "to",
        detail: detail.into(),
    })?;
    let from = parse_mailbox(&config.from).map_err(|detail| MailError::InvalidInput {
        field: "from",
        detail: detail.into(),
    })?;
    let reply_to = match config.reply_to.as_deref() {
        Some(raw) => Some(
            parse_mailbox(raw).map_err(|detail| MailError::InvalidInput {
                field: "reply_to",
                detail: detail.into(),
            })?,
        ),
        None => None,
    };

    let message = build_message(from, to, reply_to, &rendered)?;

    instrukt_outside::http::ensure_crypto_provider();

    let mut tls_builder = TlsParametersBuilder::new(config.host.clone());
    if let Some(der) = ctx.extra_root_ca_der {
        let cert = Certificate::from_der(der.to_vec()).map_err(|_| MailError::TlsFailed {
            host: config.host.clone(),
            port: config.port,
            detail: "invalid custom root CA certificate".into(),
        })?;
        tls_builder = tls_builder.add_root_certificate(cert);
    }
    let tls_params = tls_builder
        .build_rustls()
        .map_err(|_| MailError::TlsFailed {
            host: config.host.clone(),
            port: config.port,
            detail: "failed to initialize rustls TLS parameters".into(),
        })?;

    let credentials =
        Credentials::new(config.username.clone(), config.password.expose().to_owned());

    let builder = match config.tls {
        EmailTlsMode::StartTls => {
            AsyncSmtpTransport::<Tokio1Executor>::starttls_relay(&config.host)
                .map_err(|_| MailError::ConnectionFailed {
                    host: config.host.clone(),
                    port: config.port,
                    detail: "invalid SMTP relay hostname".into(),
                })?
                .tls(Tls::Required(tls_params))
        }
        EmailTlsMode::Implicit => AsyncSmtpTransport::<Tokio1Executor>::relay(&config.host)
            .map_err(|_| MailError::ConnectionFailed {
                host: config.host.clone(),
                port: config.port,
                detail: "invalid SMTP relay hostname".into(),
            })?
            .tls(Tls::Wrapper(tls_params)),
    };

    let transport = builder
        .port(config.port)
        .timeout(Some(ctx.timeout))
        .hello_name(ClientId::Domain(SMTP_CLIENT_HELLO_DOMAIN.into()))
        .credentials(credentials)
        .build();

    let send_outcome = tokio::time::timeout(ctx.timeout, transport.send(message)).await;

    let call_key = CallKey::new(SMTP_SERVICE_NAME, company.as_str(), ctx.caller);
    ctx.meter.record_call(&call_key, "", true, ctx.meter.now());

    match send_outcome {
        Ok(Ok(_response)) => {
            tracing::info!(
                target: "instrukt::company::mail",
                company = %company,
                caller = %ctx.caller,
                host = %config.host,
                port = config.port,
                tls = config.tls.as_str(),
                "outbound transactional email accepted by SMTP relay"
            );
            Ok(MailDelivery {
                company: company.clone(),
                host: config.host.clone(),
                port: config.port,
                tls: config.tls,
                from: config.from.clone(),
                to: to_raw.trim().to_owned(),
                template_source: rendered.source,
            })
        }
        Ok(Err(err)) => {
            let classified = classify_smtp_error(&config.host, config.port, &err);
            tracing::warn!(
                target: "instrukt::company::mail",
                company = %company,
                caller = %ctx.caller,
                host = %config.host,
                port = config.port,
                tls = config.tls.as_str(),
                error = %classified,
                "outbound transactional email delivery failed"
            );
            Err(classified)
        }
        Err(_elapsed) => {
            let err = MailError::Timeout {
                host: config.host.clone(),
                port: config.port,
            };
            tracing::warn!(
                target: "instrukt::company::mail",
                company = %company,
                caller = %ctx.caller,
                host = %config.host,
                port = config.port,
                tls = config.tls.as_str(),
                error = %err,
                "outbound transactional email delivery timed out"
            );
            Err(err)
        }
    }
}
