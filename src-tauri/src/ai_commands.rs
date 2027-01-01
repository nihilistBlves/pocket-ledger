//! Tauri commands of Ajustes > Inteligencia (ADR 0006). The key goes in once and is
//! never returned: the UI only learns whether one is configured. The logic is in
//! `ledger_core::ai`.

use chrono::{SecondsFormat, Utc};
use ledger_core::ai::client::SdkAssistant;
use ledger_core::ai::run::{self, Options};
use ledger_core::ai::settings::{self, CONSENT_VERSION};
use ledger_core::ai::{budget, key, preview, pricing, AiError, Feature};
use serde::Serialize;
use tauri::State;
use zeroize::Zeroizing;

use crate::errors::{CommandError, ErrorCode};
use crate::state::AppState;

#[derive(Debug, Serialize)]
pub struct AiFeatureView {
    pub id: &'static str,
    /// Whether the app has the feature yet.
    pub available: bool,
    pub enabled: bool,
    pub spent_microusd: u64,
}

#[derive(Debug, Serialize)]
pub struct AiStatus {
    pub enabled: bool,
    /// Version the UI must send back when turning AI on.
    pub consent_version: i64,
    pub key_configured: bool,
    /// `invalid_key`, `no_credit` or nothing.
    pub paused: Option<&'static str>,
    /// `YYYY-MM` (UTC) of the spending below.
    pub month: String,
    pub spent_microusd: u64,
    /// Part of `spent_microusd` that belongs to no feature (key checks).
    pub other_microusd: u64,
    pub notice_microusd: u64,
    pub stop_microusd: u64,
    pub features: Vec<AiFeatureView>,
}

#[derive(Debug, Serialize)]
pub struct AiPreview {
    pub feature: &'static str,
    pub model: &'static str,
    /// The invented data as it would be in the ledger.
    pub original: Vec<String>,
    /// The request body, exactly as it would be sent.
    pub request: String,
}

fn now() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true)
}

// ------------------------------------------------------- plain functions

pub fn status(state: &AppState, now: &str) -> Result<AiStatus, CommandError> {
    state.require_ready()?;
    let key_configured = key::is_configured(state.store.as_ref())?;
    let conn = state.db.lock().map_err(|_| CommandError::new(ErrorCode::Internal))?;
    let settings = settings::load(&conn)?;
    let spent = budget::spent_by_feature(&conn, now)?;
    let of = |id: &str| {
        spent
            .iter()
            .find(|(feature, _)| feature == id)
            .map_or(0, |(_, cost)| *cost)
    };
    let features: Vec<AiFeatureView> = Feature::ALL
        .into_iter()
        .map(|f| AiFeatureView {
            id: f.id(),
            available: f.is_available(),
            enabled: f.is_available() && settings.features.contains(&f),
            spent_microusd: of(f.id()),
        })
        .collect();
    let total = budget::spent_in_month(&conn, now)?;
    let of_features: u64 = features.iter().map(|f| f.spent_microusd).sum();
    Ok(AiStatus {
        enabled: settings.enabled,
        consent_version: CONSENT_VERSION,
        key_configured,
        paused: settings.paused.map(settings::PauseReason::id),
        month: now.chars().take(7).collect(),
        spent_microusd: total,
        other_microusd: total.saturating_sub(of_features),
        notice_microusd: settings.notice_microusd,
        stop_microusd: settings.stop_microusd,
        features,
    })
}

pub fn set_enabled(
    state: &AppState,
    enabled: bool,
    consent_version: i64,
    now: &str,
) -> Result<AiStatus, CommandError> {
    state.require_ready()?;
    {
        let conn = state.db.lock().map_err(|_| CommandError::new(ErrorCode::Internal))?;
        settings::set_enabled(&conn, enabled, consent_version, now)?;
    }
    log::info!("AI {}", if enabled { "turned on" } else { "turned off" });
    status(state, now)
}

pub fn set_feature(
    state: &AppState,
    feature: &str,
    enabled: bool,
    now: &str,
) -> Result<AiStatus, CommandError> {
    state.require_ready()?;
    let feature = Feature::from_id(feature).ok_or(ErrorCode::InvalidInput)?;
    if enabled && !feature.is_available() {
        return Err(ErrorCode::AiUnavailable.into());
    }
    {
        let conn = state.db.lock().map_err(|_| CommandError::new(ErrorCode::Internal))?;
        settings::set_feature(&conn, feature, enabled)?;
    }
    status(state, now)
}

pub fn save_key(state: &AppState, pasted: &str, now: &str) -> Result<AiStatus, CommandError> {
    state.require_ready()?;
    {
        let conn = state.db.lock().map_err(|_| CommandError::new(ErrorCode::Internal))?;
        key::save(&conn, state.store.as_ref(), pasted)?;
    }
    log::info!("Claude API key saved");
    status(state, now)
}

pub fn delete_key(state: &AppState, now: &str) -> Result<AiStatus, CommandError> {
    state.require_ready()?;
    {
        let conn = state.db.lock().map_err(|_| CommandError::new(ErrorCode::Internal))?;
        key::delete(&conn, state.store.as_ref())?;
    }
    log::info!("Claude API key deleted");
    status(state, now)
}

pub fn previews() -> Result<Vec<AiPreview>, CommandError> {
    preview::samples()?
        .into_iter()
        .map(|p| {
            let body = p.request.body()?;
            Ok(AiPreview {
                feature: p.feature.id(),
                model: p.model,
                original: p.original,
                request: serde_json::to_string_pretty(&body).map_err(|_| AiError::Internal)?,
            })
        })
        .collect::<Result<_, AiError>>()
        .map_err(Into::into)
}

// ------------------------------------------------------------- commands

#[tauri::command]
pub fn ai_status(state: State<'_, AppState>) -> Result<AiStatus, CommandError> {
    status(&state, &now())
}

#[tauri::command]
pub fn ai_preview() -> Result<Vec<AiPreview>, CommandError> {
    log::debug!("AI preview, prices of {}", pricing::CHECKED_ON);
    previews()
}

#[tauri::command]
pub fn ai_set_enabled(
    state: State<'_, AppState>,
    enabled: bool,
    consent_version: i64,
) -> Result<AiStatus, CommandError> {
    set_enabled(&state, enabled, consent_version, &now())
}

#[tauri::command]
pub fn ai_set_feature(
    state: State<'_, AppState>,
    feature: String,
    enabled: bool,
) -> Result<AiStatus, CommandError> {
    set_feature(&state, &feature, enabled, &now())
}

#[tauri::command]
pub fn ai_save_key(state: State<'_, AppState>, key: String) -> Result<AiStatus, CommandError> {
    let key = Zeroizing::new(key);
    save_key(&state, &key, &now())
}

#[tauri::command]
pub fn ai_delete_key(state: State<'_, AppState>) -> Result<AiStatus, CommandError> {
    delete_key(&state, &now())
}

/// "Comprobar": the only command of this phase that reaches Anthropic.
#[tauri::command]
pub async fn ai_check_key(state: State<'_, AppState>) -> Result<AiStatus, CommandError> {
    let guard = state.try_ai()?;
    run::check_key(
        &state.db,
        state.store.as_ref(),
        SdkAssistant::new,
        &Options::at(now()),
    )
    .await?;
    drop(guard);
    status(&state, &now())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ledger_core::db::{open_in_memory, DbKey, KEY_LEN};
    use ledger_core::keystore::MemoryStore;

    const NOW: &str = "2027-01-15T10:00:00Z";
    const KEY: &str = "sk-ant-fake-key-for-tests-only";

    fn state() -> AppState {
        let conn = open_in_memory(&DbKey::from_bytes([0x11; KEY_LEN])).unwrap();
        AppState::new(conn, Box::new(MemoryStore::new()), Default::default())
    }

    #[test]
    fn starts_off_with_no_key_and_no_feature_available() {
        let status = status(&state(), NOW).unwrap();
        assert!(!status.enabled && !status.key_configured);
        assert_eq!(status.month, "2027-01");
        assert_eq!((status.notice_microusd, status.stop_microusd), (10_000_000, 12_000_000));
        assert_eq!(status.features.len(), 7);
        assert!(status.features.iter().all(|f| !f.available && !f.enabled));
    }

    #[test]
    fn the_key_is_never_returned() {
        let state = state();
        let status = save_key(&state, KEY, NOW).unwrap();
        assert!(status.key_configured);
        assert!(!serde_json::to_string(&status).unwrap().contains("sk-ant"));
        assert!(!delete_key(&state, NOW).unwrap().key_configured);
        assert_eq!(save_key(&state, "hola", NOW).unwrap_err().code, "ai_key_format");
    }

    #[test]
    fn unavailable_features_cannot_be_switched_on() {
        let error = set_feature(&state(), "chat", true, NOW).unwrap_err();
        assert_eq!(error.code, "ai_unavailable");
        let error = set_feature(&state(), "nothing", false, NOW).unwrap_err();
        assert_eq!(error.code, "invalid_input");
    }

    #[test]
    fn turning_on_needs_the_current_consent() {
        let state = state();
        assert_eq!(set_enabled(&state, true, 0, NOW).unwrap_err().code, "ai_off");
        assert!(set_enabled(&state, true, CONSENT_VERSION, NOW).unwrap().enabled);
        assert!(!set_enabled(&state, false, 0, NOW).unwrap().enabled);
    }

    #[test]
    fn one_ai_request_at_a_time_without_blocking_the_bank() {
        let state = state();
        let _guard = state.try_ai().unwrap();
        assert_eq!(state.try_ai().unwrap_err().code, "ai_busy");
        assert!(state.try_busy().is_ok());
    }

    #[test]
    fn previews_show_the_exact_request() {
        let previews = previews().unwrap();
        assert_eq!(previews.len(), 2);
        assert!(previews.iter().all(|p| p.request.contains("\"messages\"")));
    }
}
