//! Native T3 file attachment validation, upload, claim shaping, and
//! pending-upload cleanup. File bytes stay strictly in memory and are written
//! nowhere on disk.

use std::time::Duration;

use instrukt_core::config::TurnFileLimitViolation;
use instrukt_runtime::{RuntimeError, TurnFile};
use serde_json::json;

use crate::_t3_readiness::{RpcFailure, TIMEOUT, rpc_within};

/// Per-upload HTTP timeout: accommodates T3's synchronous document extraction,
/// queueing, and loopback upload writes up to `T3_DECLARATION.turn_files`'s
/// single-file limit.
pub(crate) const ATTACHMENT_UPLOAD_TIMEOUT: Duration = Duration::from_secs(45);

/// Best-effort pending-upload cleanup timeout (`attachments.delete` unlinks
/// metadata and file only).
pub(crate) const ATTACHMENT_DELETE_TIMEOUT: Duration = Duration::from_secs(2);

const UPLOAD_ROUTE_PREFIX: &str = "/api/attachments/upload/";

/// Timeout for `orchestration.launchThread` and `orchestration.dispatchCommand`:
/// uses `TIMEOUT` when no files are attached, and scales with file count up to
/// a bounded ceiling to cover T3's synchronous claim-time `documents.ensure`
/// re-extraction when upload-time extraction left no `.txt` sidecar.
pub(crate) fn attachment_command_timeout(file_count: usize) -> Duration {
    if file_count == 0 {
        TIMEOUT
    } else {
        Duration::from_secs(
            30u64
                .saturating_add((file_count as u64).saturating_mul(15))
                .min(180),
        )
    }
}

/// Validates a full batch of turn files against `T3_DECLARATION.turn_files`
/// BEFORE any T3 RPC, HTTP upload, or `before_write` callback runs.
pub(crate) fn validate_turn_files(files: &[TurnFile]) -> Result<(), RuntimeError> {
    if files.is_empty() {
        return Ok(());
    }
    let Some(limits) = crate::T3_DECLARATION.turn_files else {
        return Err(RuntimeError::Refused(
            "runtime `t3` takes no files with a turn".into(),
        ));
    };
    limits
        .validate_batch(files.iter().map(|file| {
            (
                file.name.as_str(),
                file.media_type.as_str(),
                file.bytes.len(),
            )
        }))
        .map_err(|violation| RuntimeError::Refused(violation_message(violation).into()))
}

fn violation_message(violation: TurnFileLimitViolation) -> &'static str {
    match violation {
        TurnFileLimitViolation::TooLarge => {
            "turn file exceeds runtime `t3`'s maximum single-file byte limit"
        }
        TurnFileLimitViolation::KindUnsupported => {
            "turn file violates runtime `t3`'s minimum size or name/media-type limits"
        }
        TurnFileLimitViolation::TurnLimitExceeded => {
            "turn files exceed runtime `t3`'s per-turn count or media-type byte total limit"
        }
    }
}

/// A pending attachment uploaded to T3 and ready to reference in a launch or
/// dispatch command payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct UploadedAttachment {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) mime_type: String,
    pub(crate) size_bytes: usize,
}

impl UploadedAttachment {
    /// Shapes T3's `ChatFileAttachment` payload object for the pinned release.
    pub(crate) fn to_chat_attachment_json(&self) -> serde_json::Value {
        json!({
            "type": "file",
            "id": self.id,
            "name": self.name,
            "mimeType": self.mime_type,
            "sizeBytes": self.size_bytes,
        })
    }
}

fn upload_target_url(endpoint: &url::Url, relative_url: &str) -> Result<String, RuntimeError> {
    if !relative_url.starts_with(UPLOAD_ROUTE_PREFIX)
        || relative_url.len() == UPLOAD_ROUTE_PREFIX.len()
        || relative_url.contains("..")
        || relative_url.contains('?')
        || relative_url.contains('#')
        || relative_url.contains('\\')
    {
        return Err(RuntimeError::Failed {
            runtime: "t3".into(),
            operation: "upload".into(),
            detail: "T3 returned an unrecognized attachment upload path".into(),
        });
    }
    let mut url = endpoint.clone();
    url.set_scheme("http").map_err(|_| RuntimeError::Failed {
        runtime: "t3".into(),
        operation: "upload".into(),
        detail: "cannot derive HTTP upload origin from T3 endpoint".into(),
    })?;
    url.set_path(relative_url);
    url.set_query(None);
    url.set_fragment(None);
    Ok(url.into())
}

/// Issues upload URLs and streams every `TurnFile` into T3's pending attachment
/// store over loopback HTTP. On any mid-batch failure, immediately deletes any
/// already-issued pending uploads from this batch before returning.
pub(crate) fn upload_all(
    endpoint: &url::Url,
    token: &str,
    files: &[TurnFile],
) -> Result<Vec<UploadedAttachment>, RuntimeError> {
    if files.is_empty() {
        return Ok(Vec::new());
    }
    let client = instrukt_outside::http::build_client(&instrukt_outside::http::ClientConfig {
        request_timeout: ATTACHMENT_UPLOAD_TIMEOUT,
        follow_redirects: false,
        ..Default::default()
    })
    .map_err(|error| RuntimeError::Failed {
        runtime: "t3".into(),
        operation: "upload".into(),
        detail: format!("cannot construct T3 upload HTTP client: {error}"),
    })?;

    let mut uploaded = Vec::with_capacity(files.len());
    let mut issued_ids = Vec::with_capacity(files.len());
    let bearer = format!("Bearer {token}");

    for file in files {
        let name = file.name.trim().to_owned();
        let mime_type = file.media_type.trim().to_owned();
        let size_bytes = file.bytes.len();

        let created = rpc_within(
            endpoint,
            token,
            "attachments.createUploadUrl",
            "upload",
            json!({
                "type": "file",
                "name": name,
                "mimeType": mime_type,
                "sizeBytes": size_bytes,
            }),
            TIMEOUT,
            &mut || Ok(()),
        );
        let value = match created {
            Ok(value) => value,
            Err(failure) => {
                delete_ids_best_effort(endpoint, token, &issued_ids);
                return Err(failure.into_dispatch().into_inner());
            }
        };

        let (Some(attachment_id), Some(relative_url)) = (
            value["attachmentId"].as_str().filter(|id| !id.is_empty()),
            value["relativeUrl"].as_str(),
        ) else {
            delete_ids_best_effort(endpoint, token, &issued_ids);
            return Err(RuntimeError::Failed {
                runtime: "t3".into(),
                operation: "upload".into(),
                detail: "T3 returned an invalid upload URL response".into(),
            });
        };
        let attachment_id = attachment_id.to_owned();
        issued_ids.push(attachment_id.clone());

        let url = match upload_target_url(endpoint, relative_url) {
            Ok(url) => url,
            Err(err) => {
                delete_ids_best_effort(endpoint, token, &issued_ids);
                return Err(err);
            }
        };

        let body = file.bytes.to_vec();
        let upload_outcome = instrukt_outside::runtime::block_on(async {
            let response = client
                .post(&url)
                .header(reqwest::header::AUTHORIZATION, bearer.as_str())
                .header(reqwest::header::CONTENT_TYPE, mime_type.as_str())
                .header(reqwest::header::CONTENT_LENGTH, size_bytes)
                .body(body)
                .send()
                .await
                .map_err(|error| RuntimeError::Failed {
                    runtime: "t3".into(),
                    operation: "upload".into(),
                    detail: format!("attachment upload request failed: {}", error.without_url()),
                })?;
            let status = response.status();
            if status == reqwest::StatusCode::NO_CONTENT {
                return Ok(());
            }
            let detail = response
                .text()
                .await
                .unwrap_or_else(|_| format!("HTTP {status}"));
            let detail = detail.trim();
            if status == reqwest::StatusCode::BAD_REQUEST {
                return Err(RuntimeError::Refused(if detail.is_empty() {
                    "T3 refused attachment upload (HTTP 400)".into()
                } else {
                    detail.to_owned()
                }));
            }
            Err(RuntimeError::Failed {
                runtime: "t3".into(),
                operation: "upload".into(),
                detail: if detail.is_empty() {
                    format!("attachment upload failed with HTTP {status}")
                } else {
                    format!("attachment upload failed (HTTP {status}): {detail}")
                },
            })
        });

        match upload_outcome {
            Ok(Ok(())) => uploaded.push(UploadedAttachment {
                id: attachment_id,
                name,
                mime_type,
                size_bytes,
            }),
            Ok(Err(err)) => {
                delete_ids_best_effort(endpoint, token, &issued_ids);
                return Err(err);
            }
            Err(err) => {
                delete_ids_best_effort(endpoint, token, &issued_ids);
                return Err(RuntimeError::Failed {
                    runtime: "t3".into(),
                    operation: "upload".into(),
                    detail: format!("attachment upload runtime bridge failed: {err}"),
                });
            }
        }
    }

    Ok(uploaded)
}

/// Best-effort deletion of pending uploads once the launch or dispatch command
/// has returned (or never left the client). Never masks an accepted command.
pub(crate) fn delete_best_effort(
    endpoint: &url::Url,
    token: &str,
    uploaded: &[UploadedAttachment],
) {
    let ids: Vec<String> = uploaded.iter().map(|item| item.id.clone()).collect();
    delete_ids_best_effort(endpoint, token, &ids);
}

fn delete_ids_best_effort(endpoint: &url::Url, token: &str, ids: &[String]) {
    for id in ids {
        if let Err(failure) = rpc_within(
            endpoint,
            token,
            "attachments.delete",
            "attachment cleanup",
            json!({ "attachmentId": id }),
            ATTACHMENT_DELETE_TIMEOUT,
            &mut || Ok(()),
        ) {
            let error = failure.into_dispatch().into_inner();
            tracing::warn!(
                event = "t3_pending_attachment_cleanup_failed",
                attachment_id = %id,
                %error,
                "failed to delete pending T3 attachment; server expiry will sweep it"
            );
        }
    }
}

/// Whether pending uploads issued for a command should be deleted immediately:
/// `true` on success, complete non-`Success` server `Exit` (nothing claimed),
/// unauthorized, or any pre-send failure; `false` ONLY on an unanswered
/// post-frame transport drop/timeout (`RpcFailure::Dispatch(AfterFrame(_))`) so
/// cleanup never races an in-flight T3 claim.
pub(crate) fn should_delete_uploads(outcome: &Result<serde_json::Value, RpcFailure>) -> bool {
    !matches!(
        outcome,
        Err(RpcFailure::Dispatch(
            instrukt_runtime::DispatchError::AfterFrame(_)
        ))
    )
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use instrukt_runtime::{DispatchError, RuntimeError};
    use serde_json::json;

    use super::{
        UploadedAttachment, attachment_command_timeout, should_delete_uploads, upload_target_url,
    };
    use crate::_t3_readiness::RpcFailure;

    fn ws_endpoint() -> url::Url {
        url::Url::parse("ws://127.0.0.1:41234/ws?orchestrationProtocol=2").unwrap()
    }

    fn sample_failure() -> RuntimeError {
        RuntimeError::Failed {
            runtime: "t3".into(),
            operation: "send".into(),
            detail: "boom".into(),
        }
    }

    #[test]
    fn attachment_command_timeout_uses_standard_timeout_when_empty() {
        assert_eq!(attachment_command_timeout(0), Duration::from_secs(10));
    }

    #[test]
    fn attachment_command_timeout_scales_with_file_count() {
        assert_eq!(attachment_command_timeout(2), Duration::from_secs(60));
    }

    #[test]
    fn attachment_command_timeout_caps_at_ceiling() {
        assert_eq!(attachment_command_timeout(100), Duration::from_secs(180));
    }

    #[test]
    fn chat_file_attachment_json_matches_t3_schema() {
        let item = UploadedAttachment {
            id: "pending-abc".into(),
            name: "handbook.pdf".into(),
            mime_type: "application/pdf".into(),
            size_bytes: 1234,
        };
        assert_eq!(
            item.to_chat_attachment_json(),
            json!({
                "type": "file",
                "id": "pending-abc",
                "name": "handbook.pdf",
                "mimeType": "application/pdf",
                "sizeBytes": 1234
            })
        );
    }

    #[test]
    fn should_delete_uploads_returns_true_on_success() {
        assert!(should_delete_uploads(&Ok(json!({"sequence": 1}))));
    }

    #[test]
    fn should_delete_uploads_returns_true_on_server_exit() {
        assert!(should_delete_uploads(&Err(RpcFailure::ServerExit(
            sample_failure()
        ))));
    }

    #[test]
    fn should_delete_uploads_returns_true_on_unauthorized() {
        assert!(should_delete_uploads(&Err(RpcFailure::Unauthorized(
            sample_failure()
        ))));
    }

    #[test]
    fn should_delete_uploads_returns_true_on_before_frame_failure() {
        assert!(should_delete_uploads(&Err(RpcFailure::Dispatch(
            DispatchError::BeforeFrame(sample_failure())
        ))));
    }

    #[test]
    fn should_delete_uploads_returns_true_on_before_write_failure() {
        assert!(should_delete_uploads(&Err(RpcFailure::Dispatch(
            DispatchError::BeforeWrite(sample_failure())
        ))));
    }

    #[test]
    fn should_delete_uploads_returns_false_on_after_frame_transport_failure() {
        assert!(!should_delete_uploads(&Err(RpcFailure::Dispatch(
            DispatchError::AfterFrame(sample_failure())
        ))));
    }

    #[test]
    fn upload_target_url_accepts_confined_upload_route() {
        assert_eq!(
            upload_target_url(&ws_endpoint(), "/api/attachments/upload/tok.sig").unwrap(),
            "http://127.0.0.1:41234/api/attachments/upload/tok.sig"
        );
    }

    #[test]
    fn upload_target_url_rejects_other_api_path() {
        assert!(upload_target_url(&ws_endpoint(), "/api/projects").is_err());
    }

    #[test]
    fn upload_target_url_rejects_empty_upload_token() {
        assert!(upload_target_url(&ws_endpoint(), "/api/attachments/upload/").is_err());
    }

    #[test]
    fn upload_target_url_rejects_parent_traversal() {
        assert!(upload_target_url(&ws_endpoint(), "/api/attachments/upload/../secret").is_err());
    }

    #[test]
    fn upload_target_url_rejects_query_string() {
        assert!(upload_target_url(&ws_endpoint(), "/api/attachments/upload/tok?extra=1").is_err());
    }

    #[test]
    fn upload_target_url_rejects_absolute_url() {
        assert!(
            upload_target_url(
                &ws_endpoint(),
                "https://evil.example/api/attachments/upload/tok"
            )
            .is_err()
        );
    }
}
