//! The single row of `ai_settings`.

use rusqlite::Connection;

use super::{AiError, Feature};

/// Version of the consent text shown in Ajustes. Raise it when the text changes what
/// is sent: AI then stays off until the owner accepts again.
pub const CONSENT_VERSION: i64 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PauseReason {
    InvalidKey,
    NoCredit,
}

impl PauseReason {
    pub fn id(self) -> &'static str {
        match self {
            PauseReason::InvalidKey => "invalid_key",
            PauseReason::NoCredit => "no_credit",
        }
    }

    pub fn error(self) -> AiError {
        match self {
            PauseReason::InvalidKey => AiError::InvalidKey,
            PauseReason::NoCredit => AiError::NoCredit,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    /// The master switch, only when the consent in force is the current one.
    pub enabled: bool,
    pub features: Vec<Feature>,
    pub notice_microusd: u64,
    pub stop_microusd: u64,
    pub paused: Option<PauseReason>,
}

pub fn load(conn: &Connection) -> Result<Settings, AiError> {
    let settings = conn.query_row(
        "SELECT enabled, features, notice_microusd, stop_microusd, consent_version, paused_reason
           FROM ai_settings WHERE id = 1",
        [],
        |r| {
            let enabled: bool = r.get(0)?;
            let features: String = r.get(1)?;
            let notice: i64 = r.get(2)?;
            let stop: i64 = r.get(3)?;
            let consent: Option<i64> = r.get(4)?;
            let paused: Option<String> = r.get(5)?;
            Ok(Settings {
                enabled: enabled && consent == Some(CONSENT_VERSION),
                features: features.split(',').filter_map(Feature::from_id).collect(),
                notice_microusd: notice.max(0).unsigned_abs(),
                stop_microusd: stop.max(0).unsigned_abs(),
                paused: match paused.as_deref() {
                    Some("invalid_key") => Some(PauseReason::InvalidKey),
                    Some("no_credit") => Some(PauseReason::NoCredit),
                    _ => None,
                },
            })
        },
    )?;
    Ok(settings)
}

/// Turns AI on or off. Turning it on records the consent to `consent_version`, which
/// must be the current one.
pub fn set_enabled(
    conn: &Connection,
    enabled: bool,
    consent_version: i64,
    now: &str,
) -> Result<(), AiError> {
    if enabled {
        if consent_version != CONSENT_VERSION {
            return Err(AiError::Off);
        }
        conn.execute(
            "UPDATE ai_settings SET enabled = 1, consent_version = ?1, consent_at = ?2 WHERE id = 1",
            rusqlite::params![consent_version, now],
        )?;
    } else {
        conn.execute("UPDATE ai_settings SET enabled = 0 WHERE id = 1", [])?;
    }
    Ok(())
}

pub fn set_feature(conn: &Connection, feature: Feature, on: bool) -> Result<(), AiError> {
    let mut features = load(conn)?.features;
    features.retain(|f| *f != feature);
    if on {
        features.push(feature);
    }
    let ids: Vec<&str> = features.iter().map(|f| f.id()).collect();
    conn.execute(
        "UPDATE ai_settings SET features = ?1 WHERE id = 1",
        [ids.join(",")],
    )?;
    Ok(())
}

pub fn set_paused(conn: &Connection, reason: Option<PauseReason>) -> Result<(), AiError> {
    conn.execute(
        "UPDATE ai_settings SET paused_reason = ?1 WHERE id = 1",
        [reason.map(PauseReason::id)],
    )?;
    Ok(())
}
