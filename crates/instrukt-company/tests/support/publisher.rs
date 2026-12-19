//! Shared no-op `ConversationPublisher` for `instrukt-company` integration tests.

use instrukt_runner::interfaces::ConversationPublisher;

pub struct NoopPublisher;

impl ConversationPublisher for NoopPublisher {
    fn publish(&self, _msg_id: &str, _payload: Vec<u8>) -> Result<(), String> {
        Ok(())
    }
}
