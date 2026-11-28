-- Prepared frontstage v44 delta over the golden v43 seed.
ALTER TABLE connected_conversations ADD COLUMN needs_explicit_rollover INTEGER NOT NULL DEFAULT 0;
UPDATE connected_conversations
             SET needs_explicit_rollover = 1
             WHERE reply_mode = 'turn_output'
               AND (
                   session IS NOT NULL
                   OR EXISTS (
                       SELECT 1 FROM runtime_bindings b
                       WHERE b.semantic_key = connected_conversations.semantic_key
                   )
               );
             UPDATE connected_conversations
             SET request = NULL, opening = NULL, opening_conversation = NULL
             WHERE reply_mode = 'turn_output'
               AND session IS NULL
               AND request IS NOT NULL
               AND NOT EXISTS (
                   SELECT 1 FROM runtime_bindings b
                   WHERE b.semantic_key = connected_conversations.semantic_key
               );
ALTER TABLE connected_conversations DROP COLUMN reply_mode;
ALTER TABLE connected_conversations DROP COLUMN source_identity;
ALTER TABLE connected_conversations DROP COLUMN position_json;
ALTER TABLE conversation_messages DROP COLUMN turn_update;
ALTER TABLE conversation_messages ADD COLUMN observed_run_id TEXT;
ALTER TABLE conversation_messages ADD COLUMN turn_started_at TEXT;
ALTER TABLE conversation_messages ADD COLUMN terminal_error_queued_at TEXT;
UPDATE conversation_messages
         SET dispatch_command_id = (
             SELECT b.start_key
             FROM connected_conversations c
             JOIN runtime_bindings b
               ON b.semantic_key = c.semantic_key
              AND b.session = c.session
             WHERE c.company = conversation_messages.company
               AND c.connector = conversation_messages.connector
               AND COALESCE(c.opening_conversation, c.conversation) = conversation_messages.conversation
               AND c.opening = conversation_messages.message
               AND b.start_key IS NOT NULL
             LIMIT 1
         )
         WHERE state = 'sent'
           AND dispatch_command_id IS NULL
           AND EXISTS (
               SELECT 1
               FROM connected_conversations c
               JOIN runtime_bindings b
                 ON b.semantic_key = c.semantic_key
                AND b.session = c.session
               WHERE c.company = conversation_messages.company
                 AND c.connector = conversation_messages.connector
                 AND COALESCE(c.opening_conversation, c.conversation) = conversation_messages.conversation
                 AND c.opening = conversation_messages.message
                 AND b.start_key IS NOT NULL
           );
ALTER TABLE conversation_answers ADD COLUMN source_message TEXT;
PRAGMA user_version = 44;
