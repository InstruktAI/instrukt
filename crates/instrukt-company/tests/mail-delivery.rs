//! Real-boundary integration tests for `instrukt-company::mail` over live
//! loopback TLS/STARTTLS SMTP peers and committed Git company homes
//! (`project/instrukt/spec/feature/company/mail-delivery`).

use std::collections::BTreeMap;
use std::error::Error;
use std::path::Path;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use instrukt_company::mail::{MailBody, MailContext, MailError, MailRequest, TemplateSource, send};
use instrukt_core::config::{
    Admitted, COMPANY_DOCUMENT, COMPANY_SCHEMA_VERSION, CONFIG_FILE_NAME, EmailAdmission,
    EmailTlsMode, PROJECT_SCHEMA_VERSION, SecretSource, set_secret_in,
};
use instrukt_core::fsx;
use instrukt_core::home::{Home, Opening};
use instrukt_core::ids::ProjectSlug;
use instrukt_outside::CallMeter;
use rcgen::{BasicConstraints, CertificateParams, CertifiedIssuer, IsCa, KeyPair};
use rustls::ServerConfig;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio_rustls::TlsAcceptor;

type TestResult<T = ()> = Result<T, Box<dyn Error>>;

struct TestPki {
    ca_der: Vec<u8>,
    server_config: Arc<ServerConfig>,
}

impl TestPki {
    fn for_hostname(hostname: &str) -> TestResult<Self> {
        instrukt_outside::http::ensure_crypto_provider();

        let mut ca_params = CertificateParams::new(Vec::<String>::new())?;
        ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        let ca_key = KeyPair::generate()?;
        let ca = CertifiedIssuer::self_signed(ca_params, ca_key)?;
        let ca_der = ca.der().to_vec();

        let leaf_params = CertificateParams::new(vec![hostname.to_owned()])?;
        let leaf_key = KeyPair::generate()?;
        let leaf_cert = leaf_params.signed_by(&leaf_key, &ca)?;

        let cert_chain = vec![
            CertificateDer::from(leaf_cert.der().to_vec()),
            CertificateDer::from(ca_der.clone()),
        ];
        let key_der = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(leaf_key.serialize_der()));
        let server_config = ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::aws_lc_rs::default_provider(),
        ))
        .with_safe_default_protocol_versions()?
        .with_no_client_auth()
        .with_single_cert(cert_chain, key_der)?;

        Ok(Self {
            ca_der,
            server_config: Arc::new(server_config),
        })
    }
}

#[derive(Debug, Clone)]
struct RecordedMessage {
    used_tls: bool,
    auth_lines: Vec<String>,
    mail_from: String,
    rcpt_to: Vec<String>,
    raw_data: String,
}

#[derive(Debug, Clone)]
enum ServerBehavior {
    Accept { expected_auth_b64: Option<String> },
    StripStartTls,
    RejectAuthEcho { echo_text: String },
    RejectRcptEcho { code: u16, echo_text: String },
    DropAfterData,
}

#[derive(Debug, Clone, Copy)]
enum ServerMode {
    StartTls,
    ImplicitTls,
}

struct MockSmtpServer {
    port: u16,
    received: Arc<Mutex<Vec<RecordedMessage>>>,
    plaintext_auth_seen: Arc<Mutex<usize>>,
    connection_count: Arc<Mutex<usize>>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for MockSmtpServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl MockSmtpServer {
    async fn start(
        mode: ServerMode,
        behavior: ServerBehavior,
        tls: Arc<ServerConfig>,
    ) -> TestResult<Self> {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let port = listener.local_addr()?.port();
        let received = Arc::new(Mutex::new(Vec::new()));
        let plaintext_auth_seen = Arc::new(Mutex::new(0usize));
        let connection_count = Arc::new(Mutex::new(0usize));

        let rec_clone = Arc::clone(&received);
        let auth_clone = Arc::clone(&plaintext_auth_seen);
        let conn_clone = Arc::clone(&connection_count);
        let acceptor = TlsAcceptor::from(tls);

        let task = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                if let Ok(mut count) = conn_clone.lock() {
                    *count += 1;
                }
                let acceptor = acceptor.clone();
                let behavior = behavior.clone();
                let rec = Arc::clone(&rec_clone);
                let plaintext_auth = Arc::clone(&auth_clone);
                tokio::spawn(async move {
                    match mode {
                        ServerMode::ImplicitTls => {
                            if let Ok(tls_stream) = acceptor.accept(stream).await {
                                let _ = serve_smtp_session(
                                    tls_stream,
                                    true,
                                    true,
                                    behavior,
                                    rec,
                                    plaintext_auth,
                                )
                                .await;
                            }
                        }
                        ServerMode::StartTls => {
                            let _ = serve_starttls_session(
                                stream,
                                acceptor,
                                behavior,
                                rec,
                                plaintext_auth,
                            )
                            .await;
                        }
                    }
                });
            }
        });

        Ok(Self {
            port,
            received,
            plaintext_auth_seen,
            connection_count,
            task,
        })
    }

    fn messages(&self) -> Vec<RecordedMessage> {
        self.received
            .lock()
            .map(|guard| guard.clone())
            .unwrap_or_default()
    }

    fn plaintext_auths(&self) -> usize {
        self.plaintext_auth_seen
            .lock()
            .map(|guard| *guard)
            .unwrap_or(0)
    }

    fn connections(&self) -> usize {
        self.connection_count
            .lock()
            .map(|guard| *guard)
            .unwrap_or(0)
    }
}

async fn serve_starttls_session(
    stream: tokio::net::TcpStream,
    acceptor: TlsAcceptor,
    behavior: ServerBehavior,
    received: Arc<Mutex<Vec<RecordedMessage>>>,
    plaintext_auth_seen: Arc<Mutex<usize>>,
) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream);
    reader
        .get_mut()
        .write_all(b"220 localhost ESMTP test-relay\r\n")
        .await?;

    let mut line = String::new();
    loop {
        line.clear();
        let n = reader.read_line(&mut line).await?;
        if n == 0 {
            return Ok(());
        }
        let upper = line.trim().to_ascii_uppercase();
        if upper.starts_with("EHLO") || upper.starts_with("HELO") {
            match &behavior {
                ServerBehavior::StripStartTls => {
                    reader
                        .get_mut()
                        .write_all(b"250-localhost\r\n250 AUTH PLAIN LOGIN\r\n")
                        .await?;
                }
                _ => {
                    reader
                        .get_mut()
                        .write_all(b"250-localhost\r\n250-STARTTLS\r\n250 AUTH PLAIN LOGIN\r\n")
                        .await?;
                }
            }
        } else if upper == "STARTTLS" {
            reader
                .get_mut()
                .write_all(b"220 Ready to start TLS\r\n")
                .await?;
            let raw_stream = reader.into_inner();
            let tls_stream = acceptor.accept(raw_stream).await?;
            return serve_smtp_session(
                tls_stream,
                true,
                false,
                behavior,
                received,
                plaintext_auth_seen,
            )
            .await;
        } else if upper.starts_with("AUTH") {
            if let Ok(mut count) = plaintext_auth_seen.lock() {
                *count += 1;
            }
            reader
                .get_mut()
                .write_all(b"530 Must issue STARTTLS first\r\n")
                .await?;
        } else if upper == "QUIT" {
            reader.get_mut().write_all(b"221 Bye\r\n").await?;
            return Ok(());
        } else {
            reader
                .get_mut()
                .write_all(b"500 Unknown command\r\n")
                .await?;
        }
    }
}

async fn serve_smtp_session<S>(
    stream: S,
    used_tls: bool,
    send_banner: bool,
    behavior: ServerBehavior,
    received: Arc<Mutex<Vec<RecordedMessage>>>,
    plaintext_auth_seen: Arc<Mutex<usize>>,
) -> std::io::Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let mut reader = BufReader::new(stream);
    if send_banner {
        reader
            .get_mut()
            .write_all(b"220 localhost ESMTP test-relay\r\n")
            .await?;
    }
    serve_smtp_commands(
        &mut reader,
        used_tls,
        behavior,
        received,
        plaintext_auth_seen,
    )
    .await
}

async fn serve_smtp_commands<S>(
    reader: &mut BufReader<S>,
    used_tls: bool,
    behavior: ServerBehavior,
    received: Arc<Mutex<Vec<RecordedMessage>>>,
    plaintext_auth_seen: Arc<Mutex<usize>>,
) -> std::io::Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let mut line = String::new();
    let mut auth_lines = Vec::new();
    let mut mail_from = String::new();
    let mut rcpt_to = Vec::new();

    loop {
        line.clear();
        let n = reader.read_line(&mut line).await?;
        if n == 0 {
            return Ok(());
        }
        let trimmed = line.trim_end_matches(['\r', '\n']);
        let upper = trimmed.to_ascii_uppercase();

        if upper.starts_with("EHLO") || upper.starts_with("HELO") {
            reader
                .get_mut()
                .write_all(b"250-localhost\r\n250 AUTH PLAIN LOGIN\r\n")
                .await?;
        } else if upper.starts_with("AUTH ") {
            if !used_tls && let Ok(mut count) = plaintext_auth_seen.lock() {
                *count += 1;
            }
            auth_lines.push(trimmed.to_owned());
            match &behavior {
                ServerBehavior::RejectAuthEcho { echo_text } => {
                    let resp = format!("535 5.7.8 Auth failed: {echo_text}\r\n");
                    reader.get_mut().write_all(resp.as_bytes()).await?;
                }
                ServerBehavior::Accept {
                    expected_auth_b64: Some(expected),
                } => {
                    if trimmed.contains(expected.as_str()) {
                        reader
                            .get_mut()
                            .write_all(b"235 2.7.0 Authentication successful\r\n")
                            .await?;
                    } else {
                        reader
                            .get_mut()
                            .write_all(b"535 5.7.8 Bad credentials\r\n")
                            .await?;
                    }
                }
                _ => {
                    reader
                        .get_mut()
                        .write_all(b"235 2.7.0 Authentication successful\r\n")
                        .await?;
                }
            }
        } else if upper.starts_with("MAIL FROM:") {
            mail_from = trimmed["MAIL FROM:".len()..].trim().to_owned();
            reader.get_mut().write_all(b"250 OK\r\n").await?;
        } else if upper.starts_with("RCPT TO:") {
            if let ServerBehavior::RejectRcptEcho { code, echo_text } = &behavior {
                let resp = format!("{code} 5.1.1 Rejected: {echo_text}\r\n");
                reader.get_mut().write_all(resp.as_bytes()).await?;
                continue;
            }
            rcpt_to.push(trimmed["RCPT TO:".len()..].trim().to_owned());
            reader.get_mut().write_all(b"250 OK\r\n").await?;
        } else if upper == "DATA" {
            reader
                .get_mut()
                .write_all(b"354 End data with <CR><LF>.<CR><LF>\r\n")
                .await?;
            let mut body = String::new();
            loop {
                line.clear();
                let m = reader.read_line(&mut line).await?;
                if m == 0 {
                    return Ok(());
                }
                if line == ".\r\n" || line == ".\n" {
                    break;
                }
                body.push_str(&line);
            }
            if matches!(behavior, ServerBehavior::DropAfterData) {
                // Simulate disconnect after DATA before final 250 reply.
                return Ok(());
            }
            if let Ok(mut guard) = received.lock() {
                guard.push(RecordedMessage {
                    used_tls,
                    auth_lines: auth_lines.clone(),
                    mail_from: mail_from.clone(),
                    rcpt_to: rcpt_to.clone(),
                    raw_data: body,
                });
            }
            reader.get_mut().write_all(b"250 2.0.0 Queued\r\n").await?;
        } else if upper == "QUIT" {
            reader.get_mut().write_all(b"221 Bye\r\n").await?;
            return Ok(());
        } else if upper == "RSET" || upper == "NOOP" {
            reader.get_mut().write_all(b"250 OK\r\n").await?;
        } else {
            reader
                .get_mut()
                .write_all(b"500 Unknown command\r\n")
                .await?;
        }
    }
}

fn git(dir: &Path, args: &[&str]) -> TestResult<String> {
    let output = Command::new("git")
        .current_dir(dir)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_AUTHOR_NAME", "Test User")
        .env("GIT_AUTHOR_EMAIL", "test@example.com")
        .env("GIT_COMMITTER_NAME", "Test User")
        .env("GIT_COMMITTER_EMAIL", "test@example.com")
        .args(args)
        .output()?;
    if !output.status.success() {
        return Err(format!(
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&output.stderr)
        )
        .into());
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

fn init_company_repo(
    home: &Home,
    slug: &str,
    company_name: &str,
    company_yaml: &str,
) -> TestResult<std::path::PathBuf> {
    let company_slug = ProjectSlug::parse(slug)?;
    let dir = home.company_dir(&company_slug);
    fsx::create_dir_all(&dir)?;
    fsx::write(dir.join(COMPANY_DOCUMENT), company_yaml)?;
    fsx::write(
        dir.join(CONFIG_FILE_NAME),
        format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: company-{slug}\ncompany_repository: true\ncompany_name: {company_name}\nmodules: {{todos: false}}\n"
        ),
    )?;
    if !dir.join(".git").exists() {
        git(&dir, &["init", "--quiet", "--initial-branch=main"])?;
    }
    git(&dir, &["add", COMPANY_DOCUMENT, CONFIG_FILE_NAME])?;
    git(&dir, &["commit", "--quiet", "-m", "update company config"])?;
    Ok(dir)
}

fn drain_meter_calls(meter: &CallMeter, company: &str, caller: &str) -> u64 {
    meter
        .drain()
        .counts
        .iter()
        .filter(|b| b.service == "smtp" && b.scope == company && b.caller == caller && b.charged)
        .map(|b| b.count)
        .sum()
}

fn smtp_plain_b64(user: &str, pass: &str) -> String {
    let mut raw = Vec::new();
    raw.push(0);
    raw.extend_from_slice(user.as_bytes());
    raw.push(0);
    raw.extend_from_slice(pass.as_bytes());
    base64_encode(&raw)
}

fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0];
        let b1 = *chunk.get(1).unwrap_or(&0);
        let b2 = *chunk.get(2).unwrap_or(&0);
        out.push(TABLE[(b0 >> 2) as usize] as char);
        out.push(TABLE[(((b0 & 0x03) << 4) | (b1 >> 4)) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[(((b1 & 0x0f) << 2) | (b2 >> 6)) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(b2 & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

// spec: project/instrukt/spec/feature/company/mail-delivery UC-MD1
#[tokio::test]
async fn deliver_transactional_email_over_starttls_and_implicit_tls_and_fail_closed() -> TestResult
{
    let tmp = fsx::temp_dir(&tempfile::Builder::new())?;
    let home = Home::at_user_home(tmp.path().join("home")).opened(Opening::Diagnostic);
    let pki = TestPki::for_hostname("localhost")?;
    let wrong_host_pki = TestPki::for_hostname("wrong.example")?;

    let acme_secret = "xsmtpsib-ACME-SENTINEL-SECRET-9911";
    let beta_secret = "xsmtpsib-BETA-SENTINEL-SECRET-7733";

    // 1. Real STARTTLS loopback relay verifying Acme's dedicated SMTP key.
    let starttls_server = MockSmtpServer::start(
        ServerMode::StartTls,
        ServerBehavior::Accept {
            expected_auth_b64: Some(smtp_plain_b64("acme-user@smtp.example", acme_secret)),
        },
        Arc::clone(&pki.server_config),
    )
    .await?;

    let acme_slug = ProjectSlug::parse("acme")?;
    init_company_repo(
        &home,
        "acme",
        "Acme",
        &format!(
            "schema_version: {COMPANY_SCHEMA_VERSION}\ncompany: acme\nemail:\n  host: localhost\n  port: {}\n  tls: starttls\n  username: acme-user@smtp.example\n  password: \"${{BREVO_SMTP_KEY}}\"\n  from: \"Acme via Instrukt <acme@instrukt.ai>\"\n  reply_to: \"Acme Support <support@acme.example>\"\n",
            starttls_server.port
        ),
    )?;
    set_secret_in(
        &home,
        &SecretSource::Company(acme_slug.clone()),
        "BREVO_SMTP_KEY",
        acme_secret,
    )?;

    // Second company `beta` uses the SAME `${BREVO_SMTP_KEY}` reference name
    // with its own secret in `beta/secrets.env` and connects over implicit TLS.
    let implicit_server = MockSmtpServer::start(
        ServerMode::ImplicitTls,
        ServerBehavior::Accept {
            expected_auth_b64: Some(smtp_plain_b64("beta-user@smtp.example", beta_secret)),
        },
        Arc::clone(&pki.server_config),
    )
    .await?;

    let beta_slug = ProjectSlug::parse("beta")?;
    init_company_repo(
        &home,
        "beta",
        "Beta",
        &format!(
            "schema_version: {COMPANY_SCHEMA_VERSION}\ncompany: beta\nemail:\n  host: localhost\n  port: {}\n  tls: implicit\n  username: beta-user@smtp.example\n  password: \"${{BREVO_SMTP_KEY}}\"\n  from: \"Beta via Instrukt <beta@instrukt.ai>\"\n",
            implicit_server.port
        ),
    )?;
    set_secret_in(
        &home,
        &SecretSource::Company(beta_slug.clone()),
        "BREVO_SMTP_KEY",
        beta_secret,
    )?;

    // Third company `plain` has no `email` section configured.
    let plain_slug = ProjectSlug::parse("plain")?;
    init_company_repo(
        &home,
        "plain",
        "Plain",
        &format!("schema_version: {COMPANY_SCHEMA_VERSION}\ncompany: plain\n"),
    )?;

    // Fourth company `broken` declares `email` with an unresolved secret;
    // admission must withhold email alone while still admitting the company.
    let broken_slug = ProjectSlug::parse("broken")?;
    init_company_repo(
        &home,
        "broken",
        "Broken",
        &format!(
            "schema_version: {COMPANY_SCHEMA_VERSION}\ncompany: broken\nemail:\n  host: localhost\n  port: {}\n  username: broken@smtp.example\n  password: \"${{MISSING_KEY}}\"\n  from: \"broken@instrukt.ai\"\n",
            starttls_server.port
        ),
    )?;

    let candidate = Admitted::load(&home)?;
    assert!(
        candidate.complete,
        "email-only failure must keep generation complete"
    );
    let acme = candidate
        .generation
        .company(&acme_slug)
        .ok_or("missing acme")?;
    let beta = candidate
        .generation
        .company(&beta_slug)
        .ok_or("missing beta")?;
    let plain = candidate
        .generation
        .company(&plain_slug)
        .ok_or("missing plain")?;
    let broken = candidate
        .generation
        .company(&broken_slug)
        .ok_or("missing broken")?;
    assert!(matches!(broken.email, EmailAdmission::Withheld(_)));

    let meter = CallMeter::default();
    let ctx = MailContext::new(&meter, "help_desk_flow")
        .with_timeout(Duration::from_secs(5))
        .with_extra_root_ca_der(&pki.ca_der);

    // Direct STARTTLS send for `acme`.
    let delivery = send(
        acme,
        &MailRequest {
            to: "customer@example.com".into(),
            body: MailBody::Direct {
                subject: "Late reply from Acme".into(),
                text: "Here is your update.".into(),
                html: Some("<p>Here is your update.</p>".into()),
            },
        },
        &ctx,
    )
    .await?;
    assert_eq!(delivery.company, acme_slug);
    assert_eq!(delivery.tls, EmailTlsMode::StartTls);
    assert_eq!(delivery.from, "Acme via Instrukt <acme@instrukt.ai>");
    assert_eq!(delivery.template_source, None);
    assert_eq!(drain_meter_calls(&meter, "acme", "help_desk_flow"), 1);
    assert_eq!(starttls_server.plaintext_auths(), 0);
    let acme_msgs = starttls_server.messages();
    assert_eq!(acme_msgs.len(), 1);
    assert!(acme_msgs[0].used_tls);
    assert!(!acme_msgs[0].auth_lines.is_empty());
    assert_eq!(acme_msgs[0].mail_from, "<acme@instrukt.ai>");
    assert_eq!(acme_msgs[0].rcpt_to, vec!["<customer@example.com>"]);
    assert!(
        acme_msgs[0].raw_data.contains("Reply-To:")
            && acme_msgs[0].raw_data.contains("support@acme.example"),
        "unexpected raw_data:\n{}",
        acme_msgs[0].raw_data
    );
    assert!(
        acme_msgs[0]
            .raw_data
            .contains("Subject: Late reply from Acme")
    );
    assert!(acme_msgs[0].raw_data.contains("Here is your update."));

    // Direct implicit TLS send for `beta` (proving per-company secret isolation).
    let beta_ctx = MailContext::new(&meter, "lead_pickup")
        .with_timeout(Duration::from_secs(5))
        .with_extra_root_ca_der(&pki.ca_der);
    let beta_delivery = send(
        beta,
        &MailRequest {
            to: "owner@beta.example".into(),
            body: MailBody::Direct {
                subject: "New lead".into(),
                text: "A visitor left their email.".into(),
                html: None,
            },
        },
        &beta_ctx,
    )
    .await?;
    assert_eq!(beta_delivery.tls, EmailTlsMode::Implicit);
    assert_eq!(drain_meter_calls(&meter, "beta", "lead_pickup"), 1);
    assert_eq!(implicit_server.messages().len(), 1);

    // Unconfigured and withheld companies fail closed locally with zero SMTP calls.
    let err = send(
        plain,
        &MailRequest {
            to: "customer@example.com".into(),
            body: MailBody::Direct {
                subject: "Hi".into(),
                text: "Body".into(),
                html: None,
            },
        },
        &ctx,
    )
    .await
    .expect_err("unconfigured company must fail closed");
    assert!(matches!(err, MailError::NotConfigured { .. }), "{err:?}");
    assert_eq!(drain_meter_calls(&meter, "plain", "help_desk_flow"), 0);

    let err = send(
        broken,
        &MailRequest {
            to: "customer@example.com".into(),
            body: MailBody::Direct {
                subject: "Hi".into(),
                text: "Body".into(),
                html: None,
            },
        },
        &ctx,
    )
    .await
    .expect_err("withheld email config must fail closed");
    assert!(matches!(err, MailError::ConfigWithheld { .. }), "{err:?}");
    assert_eq!(drain_meter_calls(&meter, "broken", "help_desk_flow"), 0);

    // Invalid recipient and CRLF header injection fail closed locally with zero SMTP calls.
    for bad_req in [
        MailRequest {
            to: "not-an-email".into(),
            body: MailBody::Direct {
                subject: "Valid".into(),
                text: "Body".into(),
                html: None,
            },
        },
        MailRequest {
            to: "victim@example.com\r\nBcc: evil@example.com".into(),
            body: MailBody::Direct {
                subject: "Valid".into(),
                text: "Body".into(),
                html: None,
            },
        },
        MailRequest {
            to: "victim@example.com".into(),
            body: MailBody::Direct {
                subject: "Hello\r\nBcc: evil@example.com".into(),
                text: "Body".into(),
                html: None,
            },
        },
    ] {
        let err = send(acme, &bad_req, &ctx)
            .await
            .expect_err("malformed recipient or CRLF injection must fail locally");
        assert!(matches!(err, MailError::InvalidInput { .. }), "{err:?}");
    }
    assert_eq!(
        drain_meter_calls(&meter, "acme", "help_desk_flow"),
        0,
        "local validation failures must not incur SMTP calls"
    );

    // Untrusted CA fails TLS verification without sending credentials.
    let untrusted_ctx =
        MailContext::new(&meter, "tls_untrusted").with_timeout(Duration::from_secs(5));
    let err = send(
        acme,
        &MailRequest {
            to: "customer@example.com".into(),
            body: MailBody::Direct {
                subject: "Should fail TLS".into(),
                text: "Body".into(),
                html: None,
            },
        },
        &untrusted_ctx,
    )
    .await
    .expect_err("untrusted cert must fail TLS");
    assert!(matches!(err, MailError::TlsFailed { .. }), "{err:?}");
    assert_eq!(starttls_server.plaintext_auths(), 0);
    assert_eq!(starttls_server.messages().len(), 1);

    // Stripped STARTTLS fails before AUTH — zero plaintext credential transmission.
    let stripped_server = MockSmtpServer::start(
        ServerMode::StartTls,
        ServerBehavior::StripStartTls,
        Arc::clone(&pki.server_config),
    )
    .await?;
    let mut acme_stripped = acme.clone();
    if let EmailAdmission::Admitted(ref mut cfg) = acme_stripped.email {
        cfg.port = stripped_server.port;
    }
    let err = send(
        &acme_stripped,
        &MailRequest {
            to: "customer@example.com".into(),
            body: MailBody::Direct {
                subject: "No plaintext".into(),
                text: "Body".into(),
                html: None,
            },
        },
        &ctx,
    )
    .await
    .expect_err("stripped STARTTLS must fail closed");
    assert!(matches!(err, MailError::TlsFailed { .. }), "{err:?}");
    assert_eq!(stripped_server.plaintext_auths(), 0);

    // Wrong hostname certificate fails hostname verification.
    let wrong_host_server = MockSmtpServer::start(
        ServerMode::StartTls,
        ServerBehavior::Accept {
            expected_auth_b64: None,
        },
        Arc::clone(&wrong_host_pki.server_config),
    )
    .await?;
    let mut acme_wrong_host = acme.clone();
    if let EmailAdmission::Admitted(ref mut cfg) = acme_wrong_host.email {
        cfg.port = wrong_host_server.port;
    }
    let wrong_ctx = MailContext::new(&meter, "tls_wrong_host")
        .with_timeout(Duration::from_secs(5))
        .with_extra_root_ca_der(&wrong_host_pki.ca_der);
    let err = send(
        &acme_wrong_host,
        &MailRequest {
            to: "customer@example.com".into(),
            body: MailBody::Direct {
                subject: "Wrong host".into(),
                text: "Body".into(),
                html: None,
            },
        },
        &wrong_ctx,
    )
    .await
    .expect_err("wrong certificate hostname must fail TLS");
    assert!(matches!(err, MailError::TlsFailed { .. }), "{err:?}");
    assert_eq!(wrong_host_server.messages().len(), 0);

    // Auth failure (535) echoing the sentinel secret must never disclose it.
    let auth_fail_server = MockSmtpServer::start(
        ServerMode::StartTls,
        ServerBehavior::RejectAuthEcho {
            echo_text: format!("rejected secret {acme_secret}"),
        },
        Arc::clone(&pki.server_config),
    )
    .await?;
    let mut acme_auth_fail = acme.clone();
    if let EmailAdmission::Admitted(ref mut cfg) = acme_auth_fail.email {
        cfg.port = auth_fail_server.port;
    }
    let err = send(
        &acme_auth_fail,
        &MailRequest {
            to: "customer@example.com".into(),
            body: MailBody::Direct {
                subject: "Auth fail".into(),
                text: "Body".into(),
                html: None,
            },
        },
        &ctx,
    )
    .await
    .expect_err("535 auth error must fail closed");
    assert!(
        matches!(
            err,
            MailError::AuthFailed {
                code: Some(535),
                ..
            }
        ),
        "{err:?}"
    );
    assert!(
        !err.to_string().contains(acme_secret),
        "secret leaked in Display: {err}"
    );
    assert!(
        !format!("{err:?}").contains(acme_secret),
        "secret leaked in Debug: {err:?}"
    );
    assert!(
        !format!("{acme:?}").contains(acme_secret),
        "secret leaked in AdmittedCompany Debug"
    );

    // Permanent SMTP refusal (550) echoing the sentinel secret must never disclose it.
    let reject_server = MockSmtpServer::start(
        ServerMode::StartTls,
        ServerBehavior::RejectRcptEcho {
            code: 550,
            echo_text: format!("refused with {acme_secret}"),
        },
        Arc::clone(&pki.server_config),
    )
    .await?;
    let mut acme_reject = acme.clone();
    if let EmailAdmission::Admitted(ref mut cfg) = acme_reject.email {
        cfg.port = reject_server.port;
    }
    let err = send(
        &acme_reject,
        &MailRequest {
            to: "customer@example.com".into(),
            body: MailBody::Direct {
                subject: "Refused".into(),
                text: "Body".into(),
                html: None,
            },
        },
        &ctx,
    )
    .await
    .expect_err("550 refusal must fail closed");
    assert!(
        matches!(
            err,
            MailError::Rejected {
                code: 550,
                transient: false,
                ..
            }
        ),
        "{err:?}"
    );
    assert!(
        !err.to_string().contains(acme_secret),
        "secret leaked: {err}"
    );

    // Disconnect after DATA reports DeliveryUncertain and does NOT auto-retry.
    let drop_server = MockSmtpServer::start(
        ServerMode::StartTls,
        ServerBehavior::DropAfterData,
        Arc::clone(&pki.server_config),
    )
    .await?;
    let mut acme_drop = acme.clone();
    if let EmailAdmission::Admitted(ref mut cfg) = acme_drop.email {
        cfg.port = drop_server.port;
    }
    let err = send(
        &acme_drop,
        &MailRequest {
            to: "customer@example.com".into(),
            body: MailBody::Direct {
                subject: "Drop after DATA".into(),
                text: "Body".into(),
                html: None,
            },
        },
        &ctx,
    )
    .await
    .expect_err("disconnect after DATA must fail as uncertain");
    assert!(
        matches!(err, MailError::DeliveryUncertain { .. }),
        "{err:?}"
    );
    assert_eq!(
        drop_server.connections(),
        1,
        "must never auto-resend on uncertain delivery"
    );

    Ok(())
}

// spec: project/instrukt/spec/feature/company/mail-delivery UC-MD2
#[tokio::test]
async fn deliver_templated_email_with_trial_defaults_and_graduated_company_override() -> TestResult
{
    let tmp = fsx::temp_dir(&tempfile::Builder::new())?;
    let home = Home::at_user_home(tmp.path().join("home")).opened(Opening::Diagnostic);
    let pki = TestPki::for_hostname("localhost")?;

    let trial_secret = "xsmtpsib-TRIAL-BREVO-KEY-111";
    let graduated_secret = "graduated-m365-smtp-key-222";

    let trial_relay = MockSmtpServer::start(
        ServerMode::StartTls,
        ServerBehavior::Accept {
            expected_auth_b64: Some(smtp_plain_b64("trial-acme@brevo.example", trial_secret)),
        },
        Arc::clone(&pki.server_config),
    )
    .await?;

    let graduated_relay = MockSmtpServer::start(
        ServerMode::ImplicitTls,
        ServerBehavior::Accept {
            expected_auth_b64: Some(smtp_plain_b64("support@acme.example", graduated_secret)),
        },
        Arc::clone(&pki.server_config),
    )
    .await?;

    let acme_slug = ProjectSlug::parse("acme")?;
    let company_dir = init_company_repo(
        &home,
        "acme",
        "Acme",
        &format!(
            "schema_version: {COMPANY_SCHEMA_VERSION}\ncompany: acme\nemail:\n  host: localhost\n  port: {}\n  tls: starttls\n  username: trial-acme@brevo.example\n  password: \"${{BREVO_SMTP_KEY}}\"\n  from: \"Acme via Instrukt <acme@instrukt.ai>\"\n",
            trial_relay.port
        ),
    )?;
    set_secret_in(
        &home,
        &SecretSource::Company(acme_slug.clone()),
        "BREVO_SMTP_KEY",
        trial_secret,
    )?;

    let meter = CallMeter::default();
    let ctx = MailContext::new(&meter, "help_desk_flow")
        .with_timeout(Duration::from_secs(5))
        .with_extra_root_ca_der(&pki.ca_der);

    let mut vars = BTreeMap::new();
    vars.insert("company_name".into(), serde_json::json!("Acme <Corp>"));
    vars.insert(
        "verification_url".into(),
        serde_json::json!("https://help.acme.example/verify?t=abc&next=1"),
    );

    let caller_request = MailRequest {
        to: "visitor@example.com".into(),
        body: MailBody::Template {
            name: "verification".into(),
            variables: vars.clone(),
            subject_override: None,
        },
    };

    // 1. Trial company with zero template files renders the shipped default template
    //    and delivers through the trial Brevo SMTP relay, HTML-escaping variables.
    let trial_gen = Admitted::load(&home)?;
    let trial_acme = trial_gen
        .generation
        .company(&acme_slug)
        .ok_or("missing acme")?;
    let first = send(trial_acme, &caller_request, &ctx).await?;
    assert_eq!(
        first.template_source,
        Some(TemplateSource::ShippedDefault {
            name: "verification".into(),
        })
    );
    assert_eq!(first.from, "Acme via Instrukt <acme@instrukt.ai>");
    let trial_msgs = trial_relay.messages();
    assert_eq!(trial_msgs.len(), 1);
    assert!(
        trial_msgs[0]
            .raw_data
            .contains("Verify your email for Acme <Corp>")
    );
    // HTML part must escape `<Corp>` and `&` in URL attribute (unwrapping MIME soft wraps & `=3D`).
    let decoded_trial = trial_msgs[0]
        .raw_data
        .replace("=\r\n", "")
        .replace("=3D", "=");
    assert!(
        decoded_trial.contains("Acme &lt;Corp&gt;"),
        "{decoded_trial}"
    );
    assert!(
        decoded_trial.contains("https://help.acme.example/verify?t=abc&amp;next=1"),
        "{decoded_trial}"
    );
    assert!(!decoded_trial.contains("<Corp></p>"), "{decoded_trial}");

    // 2. Uncommitted dirty working-tree template override is ignored!
    fsx::create_dir_all(company_dir.join("email-templates"))?;
    fsx::write(
        company_dir.join("email-templates/verification.yaml"),
        "subject: \"DIRTY UNCOMMITTED\"\ntext: \"Dirty\"\n",
    )?;
    let still_trial = send(trial_acme, &caller_request, &ctx).await?;
    assert_eq!(
        still_trial.template_source,
        Some(TemplateSource::ShippedDefault {
            name: "verification".into(),
        })
    );

    // 3. Company graduates: updates committed `company.yaml` to its own SMTP relay
    //    and sender identity, stores its new SMTP key, and commits its own template.
    set_secret_in(
        &home,
        &SecretSource::Company(acme_slug.clone()),
        "COMPANY_SMTP_KEY",
        graduated_secret,
    )?;
    fsx::write(
        company_dir.join(COMPANY_DOCUMENT),
        format!(
            "schema_version: {COMPANY_SCHEMA_VERSION}\ncompany: acme\nemail:\n  host: localhost\n  port: {}\n  tls: implicit\n  username: support@acme.example\n  password: \"${{COMPANY_SMTP_KEY}}\"\n  from: \"Acme Support <support@acme.example>\"\n",
            graduated_relay.port
        ),
    )?;
    fsx::write(
        company_dir.join("email-templates/verification.yaml"),
        "subject: \"Acme Custom Verify: {{ company_name }}\"\ntext: \"Custom text link: {{ verification_url | safe_https_url }}\"\nhtml: \"<p>Custom HTML for {{ company_name }}: <a href=\\\"{{ verification_url | safe_https_url }}\\\">Go</a></p>\"\n",
    )?;
    git(
        &company_dir,
        &["add", COMPANY_DOCUMENT, "email-templates/verification.yaml"],
    )?;
    git(
        &company_dir,
        &["commit", "--quiet", "-m", "graduate smtp and template"],
    )?;

    let grad_gen = Admitted::load(&home)?;
    let grad_acme = grad_gen
        .generation
        .company(&acme_slug)
        .ok_or("missing acme")?;
    let second = send(grad_acme, &caller_request, &ctx).await?;
    assert!(matches!(
        second.template_source,
        Some(TemplateSource::CompanyOverride { ref path, .. })
            if path == "email-templates/verification.yaml"
    ));
    assert_eq!(second.from, "Acme Support <support@acme.example>");
    assert_eq!(second.tls, EmailTlsMode::Implicit);
    let grad_msgs = graduated_relay.messages();
    assert_eq!(grad_msgs.len(), 1);
    assert!(
        grad_msgs[0]
            .raw_data
            .contains("Acme Custom Verify: Acme <Corp>")
    );
    assert!(
        grad_msgs[0]
            .raw_data
            .contains("Custom HTML for Acme &lt;Corp&gt;")
    );

    // 4. Local template failures refuse BEFORE opening an SMTP connection (0 extra calls).
    let _ = meter.drain();

    let err = send(
        grad_acme,
        &MailRequest {
            to: "visitor@example.com".into(),
            body: MailBody::Template {
                name: "unknown-template".into(),
                variables: vars.clone(),
                subject_override: None,
            },
        },
        &ctx,
    )
    .await
    .expect_err("unknown template must fail locally");
    assert!(matches!(err, MailError::TemplateNotFound { .. }), "{err:?}");

    let err = send(
        grad_acme,
        &MailRequest {
            to: "visitor@example.com".into(),
            body: MailBody::Template {
                name: "../company".into(),
                variables: vars.clone(),
                subject_override: None,
            },
        },
        &ctx,
    )
    .await
    .expect_err("traversal template name must fail locally");
    assert!(matches!(err, MailError::InvalidInput { .. }), "{err:?}");

    // Missing required variable fails locally.
    let err = send(
        grad_acme,
        &MailRequest {
            to: "visitor@example.com".into(),
            body: MailBody::Template {
                name: "verification".into(),
                variables: BTreeMap::new(),
                subject_override: None,
            },
        },
        &ctx,
    )
    .await
    .expect_err("missing template variable must fail locally");
    assert!(matches!(err, MailError::TemplateRender { .. }), "{err:?}");

    // javascript: URL rejected by `safe_https_url` filter before SMTP.
    let mut bad_url_vars = BTreeMap::new();
    bad_url_vars.insert("company_name".into(), serde_json::json!("Acme"));
    bad_url_vars.insert(
        "verification_url".into(),
        serde_json::json!("javascript:alert(1)"),
    );
    let err = send(
        grad_acme,
        &MailRequest {
            to: "visitor@example.com".into(),
            body: MailBody::Template {
                name: "verification".into(),
                variables: bad_url_vars,
                subject_override: None,
            },
        },
        &ctx,
    )
    .await
    .expect_err("javascript: URL must be refused locally");
    assert!(matches!(err, MailError::TemplateRender { .. }), "{err:?}");

    // CRLF injected via variable into rendered subject fails locally.
    let mut crlf_vars = vars.clone();
    crlf_vars.insert(
        "company_name".into(),
        serde_json::json!("Acme\r\nBcc: evil@example.com"),
    );
    let err = send(
        grad_acme,
        &MailRequest {
            to: "visitor@example.com".into(),
            body: MailBody::Template {
                name: "verification".into(),
                variables: crlf_vars,
                subject_override: None,
            },
        },
        &ctx,
    )
    .await
    .expect_err("CRLF in rendered subject must fail locally");
    assert!(matches!(err, MailError::InvalidInput { .. }), "{err:?}");

    // Malformed committed company template fails closed (never falls back to default).
    fsx::write(
        company_dir.join("email-templates/verification.yaml"),
        "subject: \"Bad\"\nunknown_key: true\ntext: \"Body\"\n",
    )?;
    git(&company_dir, &["add", "email-templates/verification.yaml"])?;
    git(&company_dir, &["commit", "--quiet", "-m", "break template"])?;
    let broken_gen = Admitted::load(&home)?;
    let broken_acme = broken_gen
        .generation
        .company(&acme_slug)
        .ok_or("missing acme")?;
    let err = send(broken_acme, &caller_request, &ctx)
        .await
        .expect_err("malformed override must fail closed without falling back");
    assert!(matches!(err, MailError::TemplateInvalid { .. }), "{err:?}");

    // Symlinked template override in committed tree is refused fail-closed.
    #[cfg(unix)]
    {
        let outside = tmp.path().join("outside-template.yaml");
        fsx::write(&outside, "subject: \"Escaped\"\ntext: \"Escaped\"\n")?;
        let tmpl_path = company_dir.join("email-templates/notification.yaml");
        fsx::symlink(&outside, &tmpl_path)?;
        git(&company_dir, &["add", "email-templates/notification.yaml"])?;
        git(
            &company_dir,
            &["commit", "--quiet", "-m", "symlink template"],
        )?;
        let sym_gen = Admitted::load(&home)?;
        let sym_acme = sym_gen
            .generation
            .company(&acme_slug)
            .ok_or("missing acme")?;
        let mut notif_vars = BTreeMap::new();
        notif_vars.insert("company_name".into(), serde_json::json!("Acme"));
        notif_vars.insert("headline".into(), serde_json::json!("Alert"));
        notif_vars.insert("message".into(), serde_json::json!("Details"));
        let err = send(
            sym_acme,
            &MailRequest {
                to: "owner@acme.example".into(),
                body: MailBody::Template {
                    name: "notification".into(),
                    variables: notif_vars,
                    subject_override: None,
                },
            },
            &ctx,
        )
        .await
        .expect_err("symlinked template must fail closed without falling back");
        assert!(matches!(err, MailError::TemplateInvalid { .. }), "{err:?}");
    }

    assert_eq!(
        drain_meter_calls(&meter, "acme", "help_desk_flow"),
        0,
        "all local template failures must incur zero SMTP calls"
    );

    Ok(())
}
