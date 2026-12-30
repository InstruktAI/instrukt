//! Provider-neutral S3-compatible object storage adapter for home backup
//! (`project/instrukt/spec/feature/runner/home-backup`).
//!
//! Encapsulates `aws-sdk-s3` behind a synchronous facade reusing
//! [`instrukt_outside::runtime::block_on`] with `RequestChecksumCalculation::WhenRequired`
//! (no `aws-chunked` streaming-trailer framing), path-style addressing, bounded
//! retries, and connect/read timeouts without an overall operation timeout.

use std::collections::BTreeSet;
use std::fmt;
use std::fs::OpenOptions;
use std::io::Write as _;
use std::num::NonZeroU32;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::Path;
use std::time::Duration;

use aws_sdk_s3::Client;
use aws_sdk_s3::config::interceptors::FinalizerInterceptorContextRef;
use aws_sdk_s3::config::retry::RetryConfig;
use aws_sdk_s3::config::timeout::TimeoutConfig;
use aws_sdk_s3::config::{
    BehaviorVersion, ConfigBag, Credentials, Intercept, Region, RequestChecksumCalculation,
    RuntimeComponents,
};
use aws_sdk_s3::error::{BoxError, DisplayErrorContext};
use aws_sdk_s3::primitives::{ByteStream, Length};
use aws_sdk_s3::types::{CompletedMultipartUpload, CompletedPart};
use aws_smithy_http_client::{Builder as HttpClientBuilder, tls};
use instrukt_core::config::BackupConfig;
use instrukt_core::fsx;
use instrukt_core::machine::MachineId;
use jiff::{SignedDuration, Timestamp};
use percent_encoding::{AsciiSet, utf8_percent_encode};
use tokio::io::AsyncReadExt as _;
use zeroize::Zeroizing;

use super::_archive::ARCHIVE_EXTENSION;
use super::_state::redact_secrets;
use super::BackupError;
use crate::keyed::{ENCODED, encode};

/// Age after which orphaned `_staging/` objects and incomplete multipart uploads
/// for this machine are cleaned up during post-validation maintenance.
pub const ORPHAN_CLEANUP_AGE: SignedDuration = SignedDuration::from_hours(24);

const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
const READ_TIMEOUT: Duration = Duration::from_secs(120);
const DEFAULT_SINGLE_UPLOAD_MAX: u64 = 64 * 1024 * 1024;
const DEFAULT_UPLOAD_PART_SIZE: u64 = 64 * 1024 * 1024;
const DEFAULT_SINGLE_COPY_MAX: u64 = 4 * 1024 * 1024 * 1024;
const DEFAULT_COPY_PART_SIZE: u64 = 512 * 1024 * 1024;

/// Size thresholds governing single-request vs multipart upload and server-side
/// copy. Production uses [`TransferThresholds::default`]; unit tests inject
/// smaller thresholds directly via [`S3Storage::with_thresholds`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TransferThresholds {
    pub single_upload_max: u64,
    pub upload_part_size: u64,
    pub single_copy_max: u64,
    pub copy_part_size: u64,
}

impl Default for TransferThresholds {
    fn default() -> Self {
        Self {
            single_upload_max: DEFAULT_SINGLE_UPLOAD_MAX,
            upload_part_size: DEFAULT_UPLOAD_PART_SIZE,
            single_copy_max: DEFAULT_SINGLE_COPY_MAX,
            copy_part_size: DEFAULT_COPY_PART_SIZE,
        }
    }
}

/// One backup generation present in remote object storage for a machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackupGeneration {
    pub key: String,
    pub filename: String,
    pub size_bytes: u64,
    pub timestamp: Option<Timestamp>,
    pub last_modified: Option<Timestamp>,
    pub validated: bool,
}

impl BackupGeneration {
    fn sort_timestamp(&self) -> Option<Timestamp> {
        self.timestamp.or(self.last_modified)
    }
}

/// Summary of retention pruning and stale orphan cleanup for one machine.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PruneReport {
    pub pruned_generations: Vec<String>,
    pub deleted_orphans: Vec<String>,
    pub aborted_uploads: Vec<String>,
}

/// Synchronous facade over an `aws-sdk-s3` client configured for one backup
/// target.
pub struct S3Storage {
    client: Client,
    bucket: String,
    prefix: Option<String>,
    thresholds: TransferThresholds,
    secrets: Vec<Zeroizing<String>>,
}

impl fmt::Debug for S3Storage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("S3Storage")
            .field("bucket", &self.bucket)
            .field("prefix", &self.prefix)
            .field("thresholds", &self.thresholds)
            .field("secrets", &"<redacted>")
            .finish()
    }
}

#[derive(Debug)]
struct MeterInterceptor {
    meter: instrukt_outside::CallMeter,
    key: instrukt_outside::CallKey,
}

impl Intercept for MeterInterceptor {
    fn name(&self) -> &'static str {
        "instrukt-outside-call-meter"
    }

    fn read_after_attempt(
        &self,
        context: &FinalizerInterceptorContextRef<'_>,
        _runtime_components: &RuntimeComponents,
        _cfg: &mut ConfigBag,
    ) -> Result<(), BoxError> {
        // Count every attempt that received a wire response or failed after
        // connecting (read timeout, post-send reset/EOF); skip pre-wire
        // request-build, user, DNS, TLS-handshake, and connect failures.
        let reached_wire = context.response().is_some()
            || context.output_or_error().is_some_and(|outcome| {
                outcome
                    .err()
                    .and_then(|err| err.as_connector_error())
                    .is_some_and(|err| {
                        !err.is_user() && instrukt_outside::http::error_chain_reached_wire(err)
                    })
            });
        if reached_wire {
            self.meter
                .record_call(&self.key, "", true, self.meter.now());
        }
        Ok(())
    }
}

impl S3Storage {
    /// Constructs a production storage client with default multipart thresholds.
    pub fn new(config: &BackupConfig) -> Self {
        Self::with_thresholds(config, TransferThresholds::default())
    }

    /// Constructs a production storage client with outside-call metering attached.
    pub fn with_meter(
        config: &BackupConfig,
        meter: instrukt_outside::CallMeter,
        caller: &str,
    ) -> Self {
        Self::build_storage(config, TransferThresholds::default(), Some((meter, caller)))
    }

    /// Constructs a storage client with explicit multipart/copy thresholds.
    pub fn with_thresholds(config: &BackupConfig, thresholds: TransferThresholds) -> Self {
        Self::build_storage(config, thresholds, None)
    }

    fn build_storage(
        config: &BackupConfig,
        thresholds: TransferThresholds,
        meter: Option<(instrukt_outside::CallMeter, &str)>,
    ) -> Self {
        let http_client = HttpClientBuilder::new()
            .tls_provider(tls::Provider::Rustls(
                tls::rustls_provider::CryptoMode::AwsLc,
            ))
            .build_https();
        let credentials = Credentials::new(
            config.access_key_id.expose(),
            config.secret_access_key.expose(),
            None,
            None,
            "instrukt-home-backup",
        );
        let timeout_config = TimeoutConfig::builder()
            .connect_timeout(CONNECT_TIMEOUT)
            .read_timeout(READ_TIMEOUT)
            .build();
        let mut sdk_builder = aws_sdk_s3::Config::builder()
            .behavior_version(BehaviorVersion::latest())
            .http_client(http_client)
            .endpoint_url(config.endpoint.as_str())
            .region(Region::new(config.region.clone()))
            .force_path_style(true)
            .credentials_provider(credentials)
            .request_checksum_calculation(RequestChecksumCalculation::WhenRequired)
            .retry_config(RetryConfig::standard())
            .timeout_config(timeout_config);
        if let Some((meter, caller)) = meter {
            let scope = format!(
                "{}/{}",
                instrukt_outside::http::redact_url(config.endpoint.as_str()).trim_end_matches('/'),
                config.bucket
            );
            sdk_builder = sdk_builder.interceptor(MeterInterceptor {
                meter,
                key: instrukt_outside::CallKey::new("s3", scope, caller),
            });
        }
        let sdk_config = sdk_builder.build();
        let client = Client::from_conf(sdk_config);
        let secrets = vec![
            Zeroizing::new(config.access_key_id.expose().to_owned()),
            Zeroizing::new(config.secret_access_key.expose().to_owned()),
        ];
        Self {
            client,
            bucket: config.bucket.clone(),
            prefix: config.prefix.clone(),
            thresholds,
            secrets,
        }
    }

    fn scrub(&self, text: &str) -> String {
        let refs: Vec<&str> = self.secrets.iter().map(|s| s.as_str()).collect();
        redact_secrets(text, &refs)
    }

    fn format_sdk_error<E>(&self, action: &str, key: &str, err: &E) -> BackupError
    where
        E: std::error::Error + 'static,
    {
        let raw = format!("{action} `{key}` failed: {}", DisplayErrorContext(err));
        BackupError::Storage(self.scrub(&raw))
    }

    fn run_async<T: Send>(
        &self,
        fut: impl std::future::Future<Output = Result<T, BackupError>> + Send,
    ) -> Result<T, BackupError> {
        instrukt_outside::runtime::block_on(fut)
            .map_err(|err| BackupError::Storage(format!("async runtime unavailable: {err}")))?
    }

    /// Uploads a local encrypted archive to `staging_key`, switching from
    /// single `PutObject` to multipart upload above `single_upload_max`.
    pub fn upload_to_staging(
        &self,
        local_path: &Path,
        local_size: u64,
        staging_key: &str,
    ) -> Result<(), BackupError> {
        let bucket = self.bucket.clone();
        let key = staging_key.to_owned();
        let path = local_path.to_path_buf();
        let thresholds = self.thresholds;
        let client = self.client.clone();

        self.run_async(async move {
            if local_size <= thresholds.single_upload_max {
                let content_length = i64::try_from(local_size).map_err(|_| {
                    BackupError::Storage(format!(
                        "archive `{key}` exceeds S3 Content-Length range ({local_size} bytes)"
                    ))
                })?;
                let body = ByteStream::read_from()
                    .path(&path)
                    .build()
                    .await
                    .map_err(|err| {
                        BackupError::Storage(self.scrub(&format!(
                            "cannot open staged archive `{}` for upload: {err}",
                            path.display()
                        )))
                    })?;
                client
                    .put_object()
                    .bucket(&bucket)
                    .key(&key)
                    .content_length(content_length)
                    .body(body)
                    .send()
                    .await
                    .map_err(|err| self.format_sdk_error("PutObject", &key, &err))?;
                return Ok(());
            }

            let part_size = thresholds.upload_part_size.max(1);
            let created = client
                .create_multipart_upload()
                .bucket(&bucket)
                .key(&key)
                .send()
                .await
                .map_err(|err| self.format_sdk_error("CreateMultipartUpload", &key, &err))?;
            let upload_id = created.upload_id().map(str::to_owned).ok_or_else(|| {
                BackupError::Storage(format!(
                    "CreateMultipartUpload `{key}` returned no upload id"
                ))
            })?;

            let upload_result: Result<(), BackupError> = async {
                let mut completed_parts = Vec::new();
                let mut offset = 0u64;
                let mut part_number = 1i32;
                while offset < local_size {
                    let remaining = local_size - offset;
                    let len = remaining.min(part_size);
                    let content_length = i64::try_from(len).map_err(|_| {
                        BackupError::Storage(format!("part {part_number} exceeds S3 length range"))
                    })?;
                    let body = ByteStream::read_from()
                        .path(&path)
                        .offset(offset)
                        .length(Length::Exact(len))
                        .build()
                        .await
                        .map_err(|err| {
                            BackupError::Storage(self.scrub(&format!(
                                "cannot read part {part_number} of `{}`: {err}",
                                path.display()
                            )))
                        })?;
                    let uploaded = client
                        .upload_part()
                        .bucket(&bucket)
                        .key(&key)
                        .upload_id(&upload_id)
                        .part_number(part_number)
                        .content_length(content_length)
                        .body(body)
                        .send()
                        .await
                        .map_err(|err| self.format_sdk_error("UploadPart", &key, &err))?;
                    completed_parts.push(
                        CompletedPart::builder()
                            .part_number(part_number)
                            .set_e_tag(uploaded.e_tag().map(str::to_owned))
                            .build(),
                    );
                    offset += len;
                    part_number = part_number.checked_add(1).ok_or_else(|| {
                        BackupError::Storage(format!(
                            "multipart upload `{key}` exceeded part count"
                        ))
                    })?;
                }
                let completed = CompletedMultipartUpload::builder()
                    .set_parts(Some(completed_parts))
                    .build();
                client
                    .complete_multipart_upload()
                    .bucket(&bucket)
                    .key(&key)
                    .upload_id(&upload_id)
                    .multipart_upload(completed)
                    .send()
                    .await
                    .map_err(|err| self.format_sdk_error("CompleteMultipartUpload", &key, &err))?;
                Ok(())
            }
            .await;

            if let Err(err) = upload_result {
                let _ = client
                    .abort_multipart_upload()
                    .bucket(&bucket)
                    .key(&key)
                    .upload_id(&upload_id)
                    .send()
                    .await;
                return Err(err);
            }
            Ok(())
        })
    }

    /// Reads object byte length via `HeadObject`.
    pub fn head_object(&self, key: &str) -> Result<u64, BackupError> {
        let bucket = self.bucket.clone();
        let key_owned = key.to_owned();
        let client = self.client.clone();
        self.run_async(async move {
            let head = client
                .head_object()
                .bucket(&bucket)
                .key(&key_owned)
                .send()
                .await
                .map_err(|err| self.format_sdk_error("HeadObject", &key_owned, &err))?;
            let length = head.content_length().ok_or_else(|| {
                BackupError::Storage(format!(
                    "HeadObject `{key_owned}` did not return Content-Length"
                ))
            })?;
            u64::try_from(length).map_err(|_| {
                BackupError::Storage(format!(
                    "HeadObject `{key_owned}` returned negative Content-Length ({length})"
                ))
            })
        })
    }

    /// Verifies `staging_key` matches `expected_size` via `HeadObject`.
    /// Pre-validation staging cleanup is owned solely by
    /// `execute_staged_backup`.
    pub fn verify_staging(&self, staging_key: &str, expected_size: u64) -> Result<(), BackupError> {
        match self.head_object(staging_key)? {
            remote_size if remote_size == expected_size => Ok(()),
            remote_size => Err(BackupError::Storage(format!(
                "staged object `{staging_key}` size mismatch: remote has {remote_size} bytes, expected {expected_size} bytes"
            ))),
        }
    }

    /// Promotes `staging_key` to `live_key` via server-side copy, switching to
    /// multipart `UploadPartCopy` above `single_copy_max`. Pre-validation
    /// staging cleanup is owned solely by `execute_staged_backup`.
    pub fn promote_staging(
        &self,
        staging_key: &str,
        live_key: &str,
        size_bytes: u64,
    ) -> Result<(), BackupError> {
        let bucket = self.bucket.clone();
        let copy_source = format!(
            "{}/{}",
            encode(&self.bucket),
            percent_encode_key(staging_key)
        );
        let live_key_owned = live_key.to_owned();
        let thresholds = self.thresholds;
        let client = self.client.clone();

        self.run_async(async move {
            if size_bytes <= thresholds.single_copy_max {
                client
                    .copy_object()
                    .bucket(&bucket)
                    .key(&live_key_owned)
                    .copy_source(&copy_source)
                    .send()
                    .await
                    .map_err(|err| self.format_sdk_error("CopyObject", &live_key_owned, &err))?;
                return Ok(());
            }

            let part_size = thresholds.copy_part_size.max(1);
            let created = client
                .create_multipart_upload()
                .bucket(&bucket)
                .key(&live_key_owned)
                .send()
                .await
                .map_err(|err| {
                    self.format_sdk_error("CreateMultipartUpload", &live_key_owned, &err)
                })?;
            let upload_id = created.upload_id().map(str::to_owned).ok_or_else(|| {
                BackupError::Storage(format!(
                    "CreateMultipartUpload `{live_key_owned}` returned no upload id"
                ))
            })?;

            let copy_result: Result<(), BackupError> = async {
                let mut completed_parts = Vec::new();
                let mut offset = 0u64;
                let mut part_number = 1i32;
                while offset < size_bytes {
                    let end = offset
                        .saturating_add(part_size)
                        .saturating_sub(1)
                        .min(size_bytes.saturating_sub(1));
                    let range = format!("bytes={offset}-{end}");
                    let copied = client
                        .upload_part_copy()
                        .bucket(&bucket)
                        .key(&live_key_owned)
                        .upload_id(&upload_id)
                        .part_number(part_number)
                        .copy_source(&copy_source)
                        .copy_source_range(range)
                        .send()
                        .await
                        .map_err(|err| {
                            self.format_sdk_error("UploadPartCopy", &live_key_owned, &err)
                        })?;
                    let etag = copied
                        .copy_part_result()
                        .and_then(|res| res.e_tag())
                        .map(str::to_owned);
                    completed_parts.push(
                        CompletedPart::builder()
                            .part_number(part_number)
                            .set_e_tag(etag)
                            .build(),
                    );
                    offset = end.saturating_add(1);
                    part_number = part_number.checked_add(1).ok_or_else(|| {
                        BackupError::Storage(format!(
                            "multipart copy `{live_key_owned}` exceeded part count"
                        ))
                    })?;
                }
                let completed = CompletedMultipartUpload::builder()
                    .set_parts(Some(completed_parts))
                    .build();
                client
                    .complete_multipart_upload()
                    .bucket(&bucket)
                    .key(&live_key_owned)
                    .upload_id(&upload_id)
                    .multipart_upload(completed)
                    .send()
                    .await
                    .map_err(|err| {
                        self.format_sdk_error("CompleteMultipartUpload", &live_key_owned, &err)
                    })?;
                Ok(())
            }
            .await;

            if let Err(err) = copy_result {
                let _ = client
                    .abort_multipart_upload()
                    .bucket(&bucket)
                    .key(&live_key_owned)
                    .upload_id(&upload_id)
                    .send()
                    .await;
                return Err(err);
            }
            Ok(())
        })
    }

    /// Writes the empty `_validated/<live_key>` marker object.
    pub fn write_validation_marker(&self, live_key: &str) -> Result<(), BackupError> {
        let marker_key = validated_key(live_key);
        let bucket = self.bucket.clone();
        let client = self.client.clone();
        self.run_async(async move {
            client
                .put_object()
                .bucket(&bucket)
                .key(&marker_key)
                .content_length(0)
                .body(ByteStream::from_static(b""))
                .send()
                .await
                .map_err(|err| self.format_sdk_error("PutObject", &marker_key, &err))?;
            Ok(())
        })
    }

    /// Deletes one object key.
    pub fn delete_object(&self, key: &str) -> Result<(), BackupError> {
        let bucket = self.bucket.clone();
        let key_owned = key.to_owned();
        let client = self.client.clone();
        self.run_async(async move {
            client
                .delete_object()
                .bucket(&bucket)
                .key(&key_owned)
                .send()
                .await
                .map_err(|err| self.format_sdk_error("DeleteObject", &key_owned, &err))?;
            Ok(())
        })
    }

    /// Streams `key` directly to `dest_path` (`create_new`, `0600`) without
    /// buffering the whole object in memory.
    pub fn download_object(&self, key: &str, dest_path: &Path) -> Result<u64, BackupError> {
        let bucket = self.bucket.clone();
        let key_owned = key.to_owned();
        let dest = dest_path.to_path_buf();
        let client = self.client.clone();
        self.run_async(async move {
            let output = client
                .get_object()
                .bucket(&bucket)
                .key(&key_owned)
                .send()
                .await
                .map_err(|err| self.format_sdk_error("GetObject", &key_owned, &err))?;
            let mut open_opts = OpenOptions::new();
            open_opts.create_new(true).write(true).mode(0o600);
            let mut file = fsx::open(&open_opts, &dest).map_err(|source| BackupError::Io {
                path: dest.clone(),
                source,
            })?;
            let mut reader = output.body.into_async_read();
            let mut buf = [0u8; 64 * 1024];
            let mut total = 0u64;
            loop {
                let read = reader.read(&mut buf).await.map_err(|err| {
                    BackupError::Storage(
                        self.scrub(&format!("streaming GetObject `{key_owned}` failed: {err}")),
                    )
                })?;
                if read == 0 {
                    break;
                }
                file.write_all(&buf[..read])
                    .map_err(|source| BackupError::Io {
                        path: dest.clone(),
                        source,
                    })?;
                total += read as u64;
            }
            file.sync_all().map_err(|source| BackupError::Io {
                path: dest.clone(),
                source,
            })?;
            Ok(total)
        })
    }

    /// Lists all generations in `machine_id`'s namespace, newest first,
    /// distinguishing validated from unvalidated generations.
    pub fn list_generations(
        &self,
        machine_id: &MachineId,
    ) -> Result<Vec<BackupGeneration>, BackupError> {
        let live_prefix = live_namespace_prefix(self.prefix.as_deref(), machine_id);
        let validated_prefix = validated_namespace_prefix(self.prefix.as_deref(), machine_id);

        let live_objects = self.list_objects_with_prefix(&live_prefix)?;
        let validated_objects = self.list_objects_with_prefix(&validated_prefix)?;

        let validated_keys: BTreeSet<String> = validated_objects
            .into_iter()
            .filter_map(|obj| obj.key.strip_prefix("_validated/").map(str::to_owned))
            .collect();

        let mut generations: Vec<BackupGeneration> = live_objects
            .into_iter()
            .filter(|obj| obj.key.starts_with(&live_prefix))
            .filter_map(|obj| {
                let filename = obj.key.strip_prefix(&live_prefix)?;
                if filename.is_empty() || filename.contains('/') {
                    return None;
                }
                let validated = validated_keys.contains(&obj.key);
                let timestamp = parse_filename_timestamp(filename);
                Some(BackupGeneration {
                    filename: filename.to_owned(),
                    key: obj.key,
                    size_bytes: obj.size_bytes,
                    timestamp,
                    last_modified: obj.last_modified,
                    validated,
                })
            })
            .collect();

        generations.sort_by(|a, b| {
            b.sort_timestamp()
                .cmp(&a.sort_timestamp())
                .then_with(|| b.key.cmp(&a.key))
        });
        Ok(generations)
    }

    /// Prunes excess generations beyond `keep` for `machine_id` (evicting
    /// unvalidated before validated, oldest first within each group, and
    /// deleting paired `_validated/<key>` markers) and removes `_staging/`
    /// objects and incomplete multipart uploads older than 24h for this machine.
    pub fn prune_and_clean_orphans(
        &self,
        machine_id: &MachineId,
        keep: NonZeroU32,
        now: Timestamp,
    ) -> Result<PruneReport, BackupError> {
        let mut report = PruneReport::default();
        let generations = self.list_generations(machine_id)?;
        let keep_count = keep.get() as usize;
        if generations.len() > keep_count {
            let excess = generations.len() - keep_count;
            let mut eviction_order = generations;
            eviction_order.sort_by(|a, b| {
                a.validated
                    .cmp(&b.validated)
                    .then_with(|| a.sort_timestamp().cmp(&b.sort_timestamp()))
                    .then_with(|| a.key.cmp(&b.key))
            });
            for victim in eviction_order.into_iter().take(excess) {
                self.delete_object(&victim.key)?;
                if victim.validated {
                    self.delete_object(&validated_key(&victim.key))?;
                }
                report.pruned_generations.push(victim.key);
            }
        }

        let cutoff = now
            .checked_sub(ORPHAN_CLEANUP_AGE)
            .unwrap_or(Timestamp::MIN);
        let staging_prefix = staging_namespace_prefix(self.prefix.as_deref(), machine_id);
        let live_prefix = live_namespace_prefix(self.prefix.as_deref(), machine_id);

        for obj in self.list_objects_with_prefix(&staging_prefix)? {
            if obj.key.starts_with(&staging_prefix)
                && obj.last_modified.is_some_and(|ts| ts < cutoff)
            {
                self.delete_object(&obj.key)?;
                report.deleted_orphans.push(obj.key);
            }
        }

        for prefix in [&staging_prefix, &live_prefix] {
            for upload in self.list_multipart_uploads_with_prefix(prefix)? {
                if upload.key.starts_with(prefix) && upload.initiated.is_some_and(|ts| ts < cutoff)
                {
                    self.abort_multipart_upload(&upload.key, &upload.upload_id)?;
                    report.aborted_uploads.push(upload.key);
                }
            }
        }

        Ok(report)
    }

    fn list_objects_with_prefix(&self, prefix: &str) -> Result<Vec<ListedObject>, BackupError> {
        let bucket = self.bucket.clone();
        let prefix_owned = prefix.to_owned();
        let client = self.client.clone();
        self.run_async(async move {
            let mut out = Vec::new();
            let mut token: Option<String> = None;
            loop {
                let mut req = client
                    .list_objects_v2()
                    .bucket(&bucket)
                    .prefix(&prefix_owned);
                if let Some(ref continuation) = token {
                    req = req.continuation_token(continuation);
                }
                let resp = req
                    .send()
                    .await
                    .map_err(|err| self.format_sdk_error("ListObjectsV2", &prefix_owned, &err))?;
                for obj in resp.contents() {
                    if let Some(key) = obj.key() {
                        let size_bytes =
                            obj.size().and_then(|n| u64::try_from(n).ok()).unwrap_or(0);
                        let last_modified = obj.last_modified().and_then(smithy_to_timestamp);
                        out.push(ListedObject {
                            key: key.to_owned(),
                            size_bytes,
                            last_modified,
                        });
                    }
                }
                if resp.is_truncated() == Some(true) {
                    token = resp.next_continuation_token().map(str::to_owned);
                    if token.is_none() {
                        break;
                    }
                } else {
                    break;
                }
            }
            Ok(out)
        })
    }

    fn list_multipart_uploads_with_prefix(
        &self,
        prefix: &str,
    ) -> Result<Vec<ListedUpload>, BackupError> {
        let bucket = self.bucket.clone();
        let prefix_owned = prefix.to_owned();
        let client = self.client.clone();
        self.run_async(async move {
            let mut out = Vec::new();
            let mut key_marker: Option<String> = None;
            let mut upload_id_marker: Option<String> = None;
            loop {
                let mut req = client
                    .list_multipart_uploads()
                    .bucket(&bucket)
                    .prefix(&prefix_owned);
                if let Some(ref km) = key_marker {
                    req = req.key_marker(km);
                }
                if let Some(ref um) = upload_id_marker {
                    req = req.upload_id_marker(um);
                }
                let resp = req.send().await.map_err(|err| {
                    self.format_sdk_error("ListMultipartUploads", &prefix_owned, &err)
                })?;
                for upload in resp.uploads() {
                    if let (Some(key), Some(upload_id)) = (upload.key(), upload.upload_id()) {
                        out.push(ListedUpload {
                            key: key.to_owned(),
                            upload_id: upload_id.to_owned(),
                            initiated: upload.initiated().and_then(smithy_to_timestamp),
                        });
                    }
                }
                if resp.is_truncated() == Some(true) {
                    key_marker = resp.next_key_marker().map(str::to_owned);
                    upload_id_marker = resp.next_upload_id_marker().map(str::to_owned);
                    if key_marker.is_none() && upload_id_marker.is_none() {
                        break;
                    }
                } else {
                    break;
                }
            }
            Ok(out)
        })
    }

    fn abort_multipart_upload(&self, key: &str, upload_id: &str) -> Result<(), BackupError> {
        let bucket = self.bucket.clone();
        let key_owned = key.to_owned();
        let upload_id_owned = upload_id.to_owned();
        let client = self.client.clone();
        self.run_async(async move {
            client
                .abort_multipart_upload()
                .bucket(&bucket)
                .key(&key_owned)
                .upload_id(&upload_id_owned)
                .send()
                .await
                .map_err(|err| self.format_sdk_error("AbortMultipartUpload", &key_owned, &err))?;
            Ok(())
        })
    }
}

struct ListedObject {
    key: String,
    size_bytes: u64,
    last_modified: Option<Timestamp>,
}

struct ListedUpload {
    key: String,
    upload_id: String,
    initiated: Option<Timestamp>,
}

fn smithy_to_timestamp(dt: &aws_sdk_s3::primitives::DateTime) -> Option<Timestamp> {
    let nanos = i32::try_from(dt.subsec_nanos()).ok()?;
    Timestamp::new(dt.secs(), nanos).ok()
}

/// Namespace for one machine: `<prefix>/<machine-id>` or `<machine-id>`.
pub(super) fn machine_namespace(prefix: Option<&str>, machine_id: &MachineId) -> String {
    match prefix
        .map(|p| p.trim_matches('/'))
        .filter(|p| !p.is_empty())
    {
        Some(p) => format!("{p}/{}", machine_id.as_str()),
        None => machine_id.as_str().to_owned(),
    }
}

pub(super) fn live_namespace_prefix(prefix: Option<&str>, machine_id: &MachineId) -> String {
    format!("{}/", machine_namespace(prefix, machine_id))
}

pub(super) fn staging_namespace_prefix(prefix: Option<&str>, machine_id: &MachineId) -> String {
    format!("_staging/{}/", machine_namespace(prefix, machine_id))
}

pub(super) fn validated_namespace_prefix(prefix: Option<&str>, machine_id: &MachineId) -> String {
    format!("_validated/{}/", machine_namespace(prefix, machine_id))
}

pub(super) fn generation_key(
    prefix: Option<&str>,
    machine_id: &MachineId,
    filename: &str,
) -> String {
    format!("{}/{filename}", machine_namespace(prefix, machine_id))
}

pub(super) fn staging_key(live_key: &str) -> String {
    format!("_staging/{live_key}")
}

pub(super) fn validated_key(live_key: &str) -> String {
    format!("_validated/{live_key}")
}

/// Parses `instrukt-home.<YYYYMMDDTHHMMSSZ>.tar.zst.age` back into a UTC
/// [`Timestamp`].
pub(super) fn parse_filename_timestamp(filename: &str) -> Option<Timestamp> {
    let middle = filename
        .strip_prefix("instrukt-home.")?
        .strip_suffix(ARCHIVE_EXTENSION)?;
    let bytes = middle.as_bytes();
    if bytes.len() != 16 || bytes[8] != b'T' || bytes[15] != b'Z' {
        return None;
    }
    let iso = format!(
        "{}-{}-{}T{}:{}:{}Z",
        &middle[0..4],
        &middle[4..6],
        &middle[6..8],
        &middle[9..11],
        &middle[11..13],
        &middle[13..15],
    );
    iso.parse().ok()
}

/// The bytes a key escapes: those of `ENCODED`, except the `/` between segments.
const KEY_ENCODED: &AsciiSet = &ENCODED.remove(b'/');

fn percent_encode_key(key: &str) -> String {
    utf8_percent_encode(key, KEY_ENCODED).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_is_encoded_per_segment_with_its_slashes_kept() {
        let ascii: String = (0u8..=127).map(char::from).collect();
        for key in [ascii.as_str(), "", "a/b c/é✓/~-_./%", "/lead/", "x//y"] {
            let per_segment = key.split('/').map(encode).collect::<Vec<_>>().join("/");
            assert_eq!(percent_encode_key(key), per_segment, "{key:?}");
        }
    }

    #[test]
    fn key_formatting_and_timestamp_parsing() {
        let mid = MachineId::parse("0123456789abcdef").unwrap();
        let name = "instrukt-home.20300106T030000Z.tar.zst.age";
        assert_eq!(
            generation_key(Some("hosts"), &mid, name),
            "hosts/0123456789abcdef/instrukt-home.20300106T030000Z.tar.zst.age"
        );
        assert_eq!(
            generation_key(None, &mid, name),
            "0123456789abcdef/instrukt-home.20300106T030000Z.tar.zst.age"
        );
        assert_eq!(
            parse_filename_timestamp(name),
            Some("2030-01-06T03:00:00Z".parse().unwrap())
        );
    }
}
