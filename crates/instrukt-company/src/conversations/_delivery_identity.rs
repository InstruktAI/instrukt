//! Stable addressed-input identities shared by delivery and retained membership.
use sha2::{Digest, Sha256};

pub(super) fn addressed_input_id(
    key: &str,
    conversation: &str,
    message: &str,
    boundary: &str,
) -> Result<String, serde_json::Error> {
    Ok(format!(
        "instrukt-company-{}",
        hex::encode(Sha256::digest(serde_json::to_vec(&(
            key,
            conversation,
            message,
            boundary
        ))?))
    ))
}
