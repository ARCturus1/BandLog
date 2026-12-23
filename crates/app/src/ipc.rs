//! WASM <-> Tauri bridge: typed invoke through the JS shim from index.html.

use js_sys::Promise;
use serde::Serialize;
use serde::de::DeserializeOwned;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::JsFuture;

use bandlog_core::error::IpcError;

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(js_namespace = ["window", "__ipc__"], js_name = invoke)]
    fn invoke_raw(cmd: &str, args: JsValue) -> Promise;
}

pub(crate) fn js_to_string(e: JsValue) -> String {
    if let Some(s) = e.as_string() {
        return s;
    }
    if let Some(e) = e.dyn_ref::<js_sys::Error>() {
        let msg = JsValue::from(e.message());
        return msg.as_string().unwrap_or_default();
    }
    format!("{e:?}")
}

/// Tauri rejects with the serialized `IpcError`; anything else (a panic,
/// a plain string) surfaces as invalid data.
fn reject_to_ipc(e: JsValue) -> IpcError {
    serde_wasm_bindgen::from_value::<IpcError>(e.clone())
        .unwrap_or_else(|_| IpcError::Invalid(js_to_string(e)))
}

/// Call a Tauri command with `args` (serialized as camelCase).
pub async fn call<A: Serialize, R: DeserializeOwned>(cmd: &str, args: &A) -> Result<R, IpcError> {
    let args = serde_wasm_bindgen::to_value(args).map_err(|e| IpcError::Invalid(e.to_string()))?;
    let value = JsFuture::from(invoke_raw(cmd, args))
        .await
        .map_err(reject_to_ipc)?;
    serde_wasm_bindgen::from_value(value).map_err(|e| IpcError::Invalid(e.to_string()))
}

/// A command without arguments.
pub async fn get<R: DeserializeOwned>(cmd: &str) -> Result<R, IpcError> {
    call(cmd, &serde_json::Value::Null).await
}
