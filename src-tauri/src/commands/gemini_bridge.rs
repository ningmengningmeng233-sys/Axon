use crate::dto::GeminiTokenIssueResult;
use crate::state::AppRuntimeState;
use crate::AppError;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use tauri::State;

#[tauri::command]
pub fn get_gemini_bridge_status(
    state: State<'_, Arc<AppRuntimeState>>,
) -> crate::native_host::GeminiBridgeStatus {
    let has_token = state.auth.has_gemini_token();
    let nc_port = state.native_control_port.load(Ordering::SeqCst);
    let gemini_mcp_url = state
        .tunnel_manager
        .state()
        .public_url()
        .filter(|_| has_token)
        .map(|u| format!("{}/mcp/<gemini-token>", u.trim_end_matches('/')));
    crate::native_host::get_gemini_bridge_status(
        has_token,
        has_token.then(|| "sha256:••••".to_string()),
        gemini_mcp_url,
        (nc_port > 0).then_some(nc_port),
    )
}

#[tauri::command]
pub fn issue_gemini_path_token(
    state: State<'_, Arc<AppRuntimeState>>,
) -> Result<GeminiTokenIssueResult, AppError> {
    let raw = state.auth.issue_gemini_token();
    let masked = if raw.len() > 8 {
        format!("{}••••{}", &raw[..4], &raw[raw.len() - 4..])
    } else {
        "••••".to_string()
    };
    let gemini_mcp_url = state
        .tunnel_manager
        .state()
        .public_url()
        .map(|u| format!("{}/mcp/{}", u.trim_end_matches('/'), raw));
    Ok(GeminiTokenIssueResult {
        token: raw,
        token_masked: masked,
        gemini_mcp_url,
    })
}

#[tauri::command]
pub fn revoke_gemini_path_token(state: State<'_, Arc<AppRuntimeState>>) -> bool {
    state.auth.revoke_gemini_token();
    true
}

#[tauri::command]
pub fn register_gemini_extension_host(
    browser: String,
    extension_id: String,
) -> Result<crate::hub::HubActionResult, AppError> {
    crate::native_host::register_gemini_extension_host(&browser, &extension_id)
}

#[tauri::command]
pub fn open_gemini_extension_folder() -> Result<(), AppError> {
    crate::native_host::open_gemini_extension_folder()
}

#[tauri::command]
pub fn list_owner_notes(
    state: State<'_, Arc<AppRuntimeState>>,
) -> Vec<crate::mcp::owner_notes::OwnerNoteItem> {
    state.owner_notes.list_recent(50)
}

#[tauri::command]
pub fn cancel_owner_note(state: State<'_, Arc<AppRuntimeState>>, id: String) -> bool {
    state.owner_notes.cancel(&id)
}

#[tauri::command]
pub fn enqueue_owner_note(
    state: State<'_, Arc<AppRuntimeState>>,
    client_tag: Option<String>,
    message: String,
    mode: Option<String>,
) -> Result<crate::mcp::owner_notes::OwnerNoteItem, AppError> {
    state.enqueue_owner_note(client_tag.as_deref(), message, mode.as_deref())
}
