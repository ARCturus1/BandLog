//! Application contexts: the band inventory cache.

use bandlog_core::model::BandView;
use leptos::prelude::*;
use leptos::task::spawn_local;

use crate::ipc;

/// Band inventory cache, shared by all screens.
pub type BandsCtx = RwSignal<Vec<BandView>>;

/// "Reload the inventory" counter: incremented after mutations.
/// Copy — so it can be captured by handlers inside reactive children (Show/For).
#[derive(Clone, Copy)]
pub struct CtxReloadBands(pub RwSignal<u32>);

impl CtxReloadBands {
    pub fn bump(&self) {
        self.0.update(|v| *v += 1);
    }
}

/// Load the inventory at startup and reload it on bump().
pub fn provide_bands() -> BandsCtx {
    let bands: BandsCtx = RwSignal::new(Vec::new());
    let reload = RwSignal::new(0u32);
    provide_context(bands);
    provide_context(CtxReloadBands(reload));

    // initial load + reload driven by the counter
    Effect::new(move |_| {
        // read the counter so the effect re-runs
        let _ = reload.get();
        let bands = bands;
        spawn_local(async move {
            match ipc::get::<Vec<BandView>>("list_bands").await {
                Ok(list) => bands.set(list),
                Err(e) => web_sys::console::error_1(&format!("list_bands: {e}").into()),
            }
        });
    });

    bands
}
