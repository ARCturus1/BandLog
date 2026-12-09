//! Контексты приложения: кэш инвентаря резинок.

use bandlog_core::model::BandView;
use leptos::prelude::*;
use leptos::task::spawn_local;

use crate::ipc;

/// Кэш резинок, общий для всех экранов.
pub type BandsCtx = RwSignal<Vec<BandView>>;

/// Счётчик «перезагрузить инвентарь»: инкрементится после мутаций.
/// Copy — чтобы захватываться в обработчиках внутри реактивных детей (Show/For).
#[derive(Clone, Copy)]
pub struct CtxReloadBands(pub RwSignal<u32>);

impl CtxReloadBands {
    pub fn bump(&self) {
        self.0.update(|v| *v += 1);
    }
}

/// Загрузить инвентарь при старте и перезагружать при bump().
pub fn provide_bands() -> BandsCtx {
    let bands: BandsCtx = RwSignal::new(Vec::new());
    let reload = RwSignal::new(0u32);
    provide_context(bands);
    provide_context(CtxReloadBands(reload));

    // первичная загрузка + перезагрузка по счётчику
    Effect::new(move |_| {
        // читаем счётчик, чтобы эффект пере-запускался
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
