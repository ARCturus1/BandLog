//! Sharing the diagnostic log out of the WebView: Web Share API → modern
//! clipboard → legacy `execCommand('copy')`. Kept free of Leptos signals so
//! the fallback chain stands on its own.

use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::JsFuture;
use web_sys::ShareData;

/// Channel that delivered the log to the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShareChannel {
    /// System share sheet (Web Share API).
    Shared,
    /// Clipboard (modern API or legacy execCommand) — the user pastes it.
    Copied,
}

/// Hand `text` to the OS: Web Share API if present, then the modern clipboard
/// API, then legacy `execCommand('copy')` on a detached textarea. Every API is
/// probed before use: Tauri's WebView may lack `navigator.share` (no share UI)
/// or run in a context where `navigator.clipboard` is absent, and calling a
/// missing method would panic and kill the task silently. The last resort
/// works even when the async clipboard API is blocked. `None` — no channel is
/// available at all.
pub async fn share_log_text(text: &str) -> Option<ShareChannel> {
    let window = web_sys::window()?;
    let nav = window.navigator();
    let nav_js = nav.unchecked_ref::<JsValue>().clone();

    // 1) Web Share API (system share sheet) — only if actually present.
    let has_share = js_sys::Reflect::get(&nav_js, &JsValue::from_str("share"))
        .ok()
        .map(|v| v.is_function())
        .unwrap_or(false);
    if has_share {
        let data = ShareData::new();
        data.set_text(text);
        if JsFuture::from(nav.share_with_data(&data)).await.is_ok() {
            return Some(ShareChannel::Shared);
        }
    }

    // 2) Modern clipboard API.
    let has_clipboard = js_sys::Reflect::get(&nav_js, &JsValue::from_str("clipboard"))
        .ok()
        .map(|v| !v.is_undefined() && !v.is_null())
        .unwrap_or(false);
    if has_clipboard
        && JsFuture::from(nav.clipboard().write_text(text))
            .await
            .is_ok()
    {
        return Some(ShareChannel::Copied);
    }

    // 3) Legacy execCommand('copy') via a detached textarea.
    if let Some(doc) = window.document()
        && let Ok(el) = doc.create_element("textarea")
        && let Some(ta) = el.dyn_ref::<web_sys::HtmlTextAreaElement>()
    {
        ta.set_value(text);
        ta.select();
        let doc_js = doc.unchecked_ref::<JsValue>().clone();
        if let Ok(exec) = js_sys::Reflect::get(&doc_js, &JsValue::from_str("execCommand"))
            && let Some(f) = exec.dyn_ref::<js_sys::Function>()
        {
            let _ = f.call1(&doc_js, &JsValue::from_str("copy"));
        }
        return Some(ShareChannel::Copied);
    }

    None
}
