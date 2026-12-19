//! Shared loopback HTTP server mimicking Microsoft Graph / Bot Framework /
//! Entra endpoints routed via [`LOOPBACK_TARGET_HOST_HEADER`].

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use instrukt_connector_teams::LOOPBACK_TARGET_HOST_HEADER;

/// Optional HTTP response `(status, headers, body)`; returning `None` drops the
/// connection without replying to simulate a mid-request transport cut.
pub type MockResponse = Option<(u16, Vec<(String, String)>, Vec<u8>)>;

pub type RequestHandler =
    Arc<dyn Fn(&str, &str, &[(String, String)], &[u8]) -> MockResponse + Send + Sync>;

pub struct MockMicrosoftServer {
    pub base_url: String,
    server: Arc<tiny_http::Server>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl Drop for MockMicrosoftServer {
    fn drop(&mut self) {
        self.server.unblock();
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

impl MockMicrosoftServer {
    pub fn start(
        handler: RequestHandler,
    ) -> Result<(Self, Arc<AtomicUsize>), Box<dyn std::error::Error>> {
        let server = Arc::new(
            tiny_http::Server::http("127.0.0.1:0")
                .map_err(|err| std::io::Error::other(err.to_string()))?,
        );
        let base_url = format!("http://{}", server.server_addr());
        let hits = Arc::new(AtomicUsize::new(0));
        let bg_server = Arc::clone(&server);
        let bg_hits = Arc::clone(&hits);
        let handle = std::thread::spawn(move || {
            for mut request in bg_server.incoming_requests() {
                bg_hits.fetch_add(1, Ordering::SeqCst);
                let host = request
                    .headers()
                    .iter()
                    .find(|h| h.field.equiv(LOOPBACK_TARGET_HOST_HEADER))
                    .map(|h| h.value.as_str().to_owned())
                    .unwrap_or_default();
                let headers: Vec<(String, String)> = request
                    .headers()
                    .iter()
                    .map(|h| {
                        (
                            h.field.as_str().as_str().to_ascii_lowercase(),
                            h.value.as_str().to_owned(),
                        )
                    })
                    .collect();
                let url = request.url().to_owned();
                let mut body = Vec::new();
                let _ = request.as_reader().read_to_end(&mut body);
                let Some((status, resp_headers, resp_body)) = handler(&host, &url, &headers, &body)
                else {
                    drop(request);
                    continue;
                };
                let mut response =
                    tiny_http::Response::from_data(resp_body).with_status_code(status);
                for (name, value) in resp_headers {
                    if let Ok(h) = tiny_http::Header::from_bytes(name.as_bytes(), value.as_bytes())
                    {
                        response = response.with_header(h);
                    }
                }
                let _ = request.respond(response);
            }
        });
        Ok((
            Self {
                base_url,
                server,
                handle: Some(handle),
            },
            hits,
        ))
    }
}
