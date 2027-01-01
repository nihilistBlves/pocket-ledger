//! The Claude API key, kept only in the OS secret store (ADR 0003). The UI sends it
//! once and can never read it back; backups do not include it.

use zeroize::Zeroizing;

use crate::keystore::SecretStore;

use super::{settings, AiError};

pub const API_KEY_ENTRY: &str = "claude-api-key";

const PREFIX: &str = "sk-ant-";
const MIN_LEN: usize = 20;
const MAX_LEN: usize = 300;

/// Saves a pasted key, replacing any previous one, and lifts a pause: the reason for
/// it belonged to the old key.
pub fn save(
    conn: &rusqlite::Connection,
    store: &dyn SecretStore,
    pasted: &str,
) -> Result<(), AiError> {
    let key = pasted.trim();
    let plausible = key.starts_with(PREFIX)
        && (MIN_LEN..=MAX_LEN).contains(&key.len())
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    if !plausible {
        return Err(AiError::KeyFormat);
    }
    store.set(API_KEY_ENTRY, key.as_bytes())?;
    settings::set_paused(conn, None)
}

pub fn load(store: &dyn SecretStore) -> Result<Option<Zeroizing<String>>, AiError> {
    let Some(bytes) = store.get(API_KEY_ENTRY)? else {
        return Ok(None);
    };
    let text = std::str::from_utf8(&bytes).map_err(|_| AiError::Internal)?;
    Ok(Some(Zeroizing::new(text.to_owned())))
}

pub fn is_configured(store: &dyn SecretStore) -> Result<bool, AiError> {
    Ok(store.get(API_KEY_ENTRY)?.is_some())
}

pub fn delete(conn: &rusqlite::Connection, store: &dyn SecretStore) -> Result<(), AiError> {
    store.delete(API_KEY_ENTRY)?;
    settings::set_paused(conn, None)
}
