//! The closed list of AI failures. No variant carries text from the API: messages
//! there can quote the request, so only the code reaches the UI or the log.

use thiserror::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum AiError {
    /// The master switch or the switch of this feature is off.
    #[error("ai_off")]
    Off,
    #[error("ai_no_key")]
    NoKey,
    /// The text pasted as a key does not look like one.
    #[error("ai_key_format")]
    KeyFormat,
    /// 401 or 403. AI stays paused until the key is replaced or checked.
    #[error("ai_invalid_key")]
    InvalidKey,
    /// No API credit. AI stays paused until the owner retries.
    #[error("ai_no_credit")]
    NoCredit,
    /// The request could pass the monthly limit of the app.
    #[error("ai_limit")]
    LimitReached,
    /// Chat only: the notice limit was passed and the owner has not confirmed.
    #[error("ai_confirm")]
    NeedsConfirmation,
    /// 429 or 5xx, also after the retry.
    #[error("ai_busy")]
    Busy,
    /// No reply: no network, a timeout or a lost connection.
    #[error("ai_offline")]
    Offline,
    /// The API refused the request itself (a bug in the app, or a changed API).
    #[error("ai_rejected")]
    Rejected,
    /// Refusal, cut-off or a reply that does not match the schema.
    #[error("ai_discarded")]
    Discarded,
    /// The request is too large to send.
    #[error("ai_too_large")]
    TooLarge,
    /// Database or secret store failure.
    #[error("ai_internal")]
    Internal,
}

impl From<rusqlite::Error> for AiError {
    fn from(_: rusqlite::Error) -> Self {
        AiError::Internal
    }
}

impl From<crate::keystore::KeystoreError> for AiError {
    fn from(_: crate::keystore::KeystoreError) -> Self {
        AiError::Internal
    }
}
