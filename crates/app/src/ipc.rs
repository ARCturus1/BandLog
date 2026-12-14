//! WASM <-> Tauri bridge: typed invoke through the JS shim from index.html.

use js_sys::Promise;
use serde::Serialize;
use serde::de::DeserializeOwned;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::JsFuture;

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

/// Call a Tauri command with `args` (serialized as camelCase).
pub async fn call<A: Serialize, R: DeserializeOwned>(cmd: &str, args: &A) -> Result<R, String> {
    let args = serde_wasm_bindgen::to_value(args).map_err(|e| e.to_string())?;
    let value = JsFuture::from(invoke_raw(cmd, args))
        .await
        .map_err(js_to_string)?;
    serde_wasm_bindgen::from_value(value).map_err(|e| e.to_string())
}

/// A command without arguments.
pub async fn get<R: DeserializeOwned>(cmd: &str) -> Result<R, String> {
    call(cmd, &serde_json::Value::Null).await
}
