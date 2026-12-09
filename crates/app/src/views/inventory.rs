//! Инвентарь: список резинок, паспорт от–до, калибровка, архив.

use bandlog_core::domain::band::CalibPoint;
use bandlog_core::model::{BandDraft, BandView, CalibrationArgs};
use leptos::prelude::*;
use leptos::task::spawn_local;

use crate::components::confirm_modal::ConfirmModal;
use crate::ipc;
use crate::state::{BandsCtx, CtxReloadBands};

/// Состояние формы редактирования/создания резинки.
#[derive(Clone, Default)]
struct BandForm {
    id: Option<String>,
    name: String,
    color: String,
    min_kg: String,
    max_kg: String,
    max_stretch: String,
}

#[component]
pub fn InventoryView() -> impl IntoView {
    let bands: BandsCtx = use_context().expect("BandsCtx");
    let reload = use_context::<CtxReloadBands>().expect("CtxReloadBands");

    let (form_open, set_form_open) = signal(false);
    let form = RwSignal::new(BandForm::default());
    let (error, set_error) = signal(String::new());
    // id of the band whose edit form is open — used to scroll the inline
    // form to the center of the viewport (see BandCard). Kept separate from
    // the form fields so typing does not re-trigger the scroll.
    let (editing_target, set_editing_target) = signal(Option::<String>::None);

    let open_new = move |_| {
        form.set(BandForm {
            max_stretch: "1.0".into(),
            ..Default::default()
        });
        set_error.set(String::new());
        set_editing_target.set(None);
        set_form_open.set(true);
    };

    let open_edit = move |b: BandView| {
        set_editing_target.set(Some(b.id.clone()));
        form.set(BandForm {
            id: Some(b.id),
            name: b.name,
            color: b.color.unwrap_or_default(),
            min_kg: b.min_kg.to_string(),
            max_kg: b.max_kg.to_string(),
            max_stretch: b.max_stretch.to_string(),
        });
        set_error.set(String::new());
        set_form_open.set(true);
    };

    let save = Callback::new(move |_| {
        let f = form.get();
        let (Ok(min), Ok(max), Ok(stretch)) = (
            f.min_kg.trim().parse::<f64>(),
            f.max_kg.trim().parse::<f64>(),
            f.max_stretch.trim().parse::<f64>(),
        ) else {
            set_error.set("min/max/stretch — числа".into());
            return;
        };
        if f.name.trim().is_empty() {
            set_error.set("Укажите название".into());
            return;
        }
        let draft = BandDraft {
            id: f.id.clone(),
            name: f.name.trim().to_string(),
            color: (!f.color.trim().is_empty()).then(|| f.color.trim().to_string()),
            length_mm: None,
            min_kg: min,
            max_kg: max,
            max_stretch: stretch,
            notes: None,
        };
        let reload = reload;
        spawn_local(async move {
            match ipc::call::<_, BandView>("save_band", &serde_json::json!({ "draft": draft }))
                .await
            {
                Ok(_) => {
                    set_form_open.set(false);
                    reload.bump();
                }
                Err(e) => set_error.set(e),
            }
        });
    });

    let cancel_form = Callback::new(move |_| set_form_open.set(false));

    // Archive ("delete") a band — confirmation modal first.
    // Un-archiving («Вернуть») is non-destructive — no confirmation.
    let (pending_band_del, set_pending_band_del) = signal(Option::<(String, String)>::None);

    let archive = move |b: BandView| {
        if b.archived {
            let reload = reload;
            spawn_local(async move {
                let _ = ipc::call::<_, ()>(
                    "archive_band",
                    &serde_json::json!({ "bandId": b.id, "archived": false }),
                )
                .await;
                reload.bump();
            });
        } else {
            set_pending_band_del.set(Some((b.id, b.name)));
        }
    };

    let confirm_archive_band = move || {
        let Some((id, _)) = pending_band_del.get() else {
            return;
        };
        let reload = reload;
        spawn_local(async move {
            let _ = ipc::call::<_, ()>(
                "archive_band",
                &serde_json::json!({ "bandId": id, "archived": true }),
            )
            .await;
            reload.bump();
        });
    };

    // Modal text — includes the band name.
    let band_del_message = Memo::new(move |_| {
        pending_band_del
            .get()
            .map(|(_, name)| format!("Убрать резинку «{name}» в архив?"))
            .unwrap_or_default()
    });

    view! {
        <div class="view">
            <div class="row spread">
                <h2>"Инвентарь"</h2>
                <button class="btn btn-primary" on:click=open_new>"＋ Резинка"</button>
            </div>

            // New band form lives at the top; the edit form renders
            // inline inside the band card being edited (see BandCard).
            <Show when=move || form_open.get() && form.get().id.is_none()>
                <BandFormCard form=form error=error save=save cancel=cancel_form />
            </Show>

            <For
                each=move || bands.get()
                // Ключ включает содержимое: правка резинки или добавление точки
                // калибровки пересоздаёт карточку с актуальными данными.
                key=|b: &BandView| format!(
                    "{}|{}|{}|{}|{}|{}|{}|{}",
                    b.id,
                    b.name,
                    b.min_kg,
                    b.max_kg,
                    b.max_stretch,
                    b.archived,
                    b.color.as_deref().unwrap_or(""),
                    b.calibration.len()
                )
                let:band
            >
                <BandCard
                    band=band
                    on_edit=open_edit
                    on_archive=archive
                    reload=reload
                    form_open=form_open
                    form=form
                    form_error=error
                    editing_target=editing_target
                    save=save
                    cancel=cancel_form
                />
            </For>

            // ---------- band archive confirmation ----------
            <Show when=move || pending_band_del.get().is_some()>
                <ConfirmModal
                    message=view! { <span>{move || band_del_message.get()}</span> }.into_any()
                    on_confirm=Callback::new(move |_| {
                        // confirm_archive_band() reads pending_band_del synchronously,
                        // so clear the signal AFTER the call.
                        confirm_archive_band();
                        set_pending_band_del.set(None);
                    })
                    on_cancel=Callback::new(move |_| set_pending_band_del.set(None))
                />
            </Show>
        </div>
    }
}

#[component]
fn BandFormCard(
    form: RwSignal<BandForm>,
    error: ReadSignal<String>,
    save: Callback<()>,
    cancel: Callback<()>,
) -> impl IntoView {
    view! {
        <div class="card band-form-card">
            <h3>
                {move || {
                    if form.get().id.is_some() {
                        "Редактировать резинку"
                    } else {
                        "Новая резинка"
                    }
                    .to_string()
                }}
            </h3>
            <label class="field">
                <span class="muted">"Название"</span>
                <input type="text" prop:value=move || form.get().name
                    on:input=move |ev| form.update(|f| f.name = event_target_value(&ev)) />
            </label>
            <div class="row">
                <label class="field grow">
                    <span class="muted">"Паспорт от, кг"</span>
                    <input type="number" step="0.5" prop:value=move || form.get().min_kg
                        on:input=move |ev| form.update(|f| f.min_kg = event_target_value(&ev)) />
                </label>
                <label class="field grow">
                    <span class="muted">"Паспорт до, кг"</span>
                    <input type="number" step="0.5" prop:value=move || form.get().max_kg
                        on:input=move |ev| form.update(|f| f.max_kg = event_target_value(&ev)) />
                </label>
                <label class="field grow">
                    <span class="muted">"Макс. растяжение (1.0=100%)"</span>
                    <input type="number" step="0.1" prop:value=move || form.get().max_stretch
                        on:input=move |ev| form.update(|f| f.max_stretch = event_target_value(&ev)) />
                </label>
            </div>
            <label class="field">
                <span class="muted">"Цвет (необязательно)"</span>
                <input type="text" prop:value=move || form.get().color
                    on:input=move |ev| form.update(|f| f.color = event_target_value(&ev)) />
            </label>
            <Show when=move || !error.get().is_empty()>
                <div class="error">{move || error.get()}</div>
            </Show>
            <div class="row">
                <button class="btn btn-primary" on:click=move |_| save.run(())>"Сохранить"</button>
                <button class="btn btn-ghost" on:click=move |_| cancel.run(())>"Отмена"</button>
            </div>
        </div>
    }
}

#[component]
fn BandCard(
    band: BandView,
    on_edit: impl Fn(BandView) + Copy + 'static,
    on_archive: impl Fn(BandView) + Copy + 'static,
    reload: CtxReloadBands,
    form_open: ReadSignal<bool>,
    form: RwSignal<BandForm>,
    /// Form-level error signal (distinct from the local calibration error).
    form_error: ReadSignal<String>,
    /// id of the band whose edit form is open (drives the scroll-to-center).
    editing_target: ReadSignal<Option<String>>,
    save: Callback<()>,
    cancel: Callback<()>,
) -> impl IntoView {
    // раскрытая калибровка — локальное состояние карточки
    let (calib_open, set_calib_open) = signal(Option::<String>::None);
    let (stretch_in, set_stretch_in) = signal(String::new());
    let (tension_in, set_tension_in) = signal(String::new());
    let (error, set_error) = signal(String::new());

    // Снапшоты полей: каждое замыкание захватывает свой клон, чтобы не было
    // конфликтов borrow-checkera при частичном перемещении полей band.
    let band_id = band.id.clone();
    let name = band.name.clone();
    let archived = band.archived;
    let passport = format!(
        "паспорт {}–{} кг · макс {}.0%",
        band.min_kg,
        band.max_kg,
        band.max_stretch * 100.0
    );
    let color_style = band.color.as_ref().map(|c| format!("background:{c}"));
    let has_color = color_style.is_some();
    // For внутри реактивного Show перестраивается при переключении, поэтому
    // each-замыкание должно захватывать Copy-обработчик (сигнал), а не
    // перемещаемую локальную переменную.
    let calibration_sig = RwSignal::new(band.calibration.clone());
    let calib_count = band.calibration.len();
    let has_calib = calib_count > 0;

    let toggle_id = band_id.clone();
    let is_open = move || calib_open.get().as_deref() == Some(band_id.as_str());
    let edit_band = band.clone();
    let archive_band = band.clone();
    // Copy-обработчик id: обработчики внутри реактивных детей Show должны
    // захватывать только Copy-значения (иначе children-замыкание станет FnOnce).
    let band_id_sig: RwSignal<String> = RwSignal::new(band.id.clone());

    // Scroll the inline edit form to the center of the viewport when it
    // opens for this band. Depends only on editing_target/form_open —
    // typing in the form fields must not re-trigger the scroll.
    let form_ref: NodeRef<leptos::html::Div> = NodeRef::default();
    Effect::new(move |_| {
        let opens_here = form_open.get()
            && editing_target.get().as_deref() == Some(band_id_sig.get_untracked().as_str());
        if opens_here && let Some(node) = form_ref.get() {
            let el: &web_sys::Element = node.as_ref();
            let opts = web_sys::ScrollIntoViewOptions::new();
            opts.set_behavior(web_sys::ScrollBehavior::Smooth);
            opts.set_block(web_sys::ScrollLogicalPosition::Center);
            el.scroll_into_view_with_scroll_into_view_options(&opts);
        }
    });

    let add_point = move |_| {
        let (Ok(pct), Ok(kg)) = (
            stretch_in.get().trim().parse::<f64>(),
            tension_in.get().trim().parse::<f64>(),
        ) else {
            set_error.set("Оба поля — числа".into());
            return;
        };
        let args = CalibrationArgs {
            band_id: band_id_sig.get_untracked(),
            points: vec![CalibPoint {
                stretch_pct: pct,
                tension_kg: kg,
            }],
        };
        spawn_local(async move {
            match ipc::call::<_, Vec<CalibPoint>>(
                "add_calibration",
                &serde_json::json!({ "args": args }),
            )
            .await
            {
                Ok(_) => {
                    set_error.set(String::new());
                    set_stretch_in.set(String::new());
                    set_tension_in.set(String::new());
                    reload.bump();
                }
                Err(e) => set_error.set(e),
            }
        });
    };

    view! {
        <div class="card band-card" class:archived=archived>
            <div class="row spread">
                <div>
                    <b>{name}</b>
                    <Show when=move || has_color>
                        <span class="color-dot" style=color_style.clone().unwrap_or_default()></span>
                    </Show>
                    <div class="muted small">
                        {passport}
                        <Show when=move || has_calib>
                            {format!(" · калибровка: {calib_count} тчк")}
                        </Show>
                    </div>
                </div>
                <div class="row">
                    <button class="btn-icon" title="Калибровка" on:click=move |_| {
                        let cur = calib_open.get();
                        let open_here = cur.as_deref() == Some(toggle_id.as_str());
                        set_calib_open.set(if open_here { None } else { Some(toggle_id.clone()) });
                    }>"⚖"</button>
                    <button class="btn-icon" title="Редактировать" on:click=move |_| on_edit(edit_band.clone())>"✎"</button>
                    <button class="btn-icon" title=if archived { "Вернуть" } else { "В архив" }
                        on:click=move |_| on_archive(archive_band.clone())>
                        {if archived { "↩" } else { "🗑" }}
                    </button>
                </div>
            </div>

            // Edit form opens inline, right inside the card of the band
            // being edited — it is visually tied to that band.
            <Show
                when=move || {
                    form_open.get()
                        && form.get().id.as_deref() == Some(band_id_sig.get_untracked().as_str())
                }
            >
                <div node_ref=form_ref>
                    <BandFormCard form=form error=form_error save=save cancel=cancel />
                </div>
            </Show>

            <Show when=is_open>
                <div class="calib">
                    <div class="muted small">"Замеры динамометром: растяжение % → натяжение кг"</div>
                    <For
                        each=move || calibration_sig.get()
                        key=|p: &CalibPoint| p.stretch_pct.to_bits()
                        let:p
                    >
                        <span class="chip">{format!("{}% → {} кг", p.stretch_pct, p.tension_kg)}</span>
                    </For>
                    <div class="row">
                        <input class="grow" type="number" placeholder="%" prop:value=stretch_in on:input=move |ev| set_stretch_in.set(event_target_value(&ev)) />
                        <input class="grow" type="number" placeholder="кг" prop:value=tension_in on:input=move |ev| set_tension_in.set(event_target_value(&ev)) />
                        <button class="btn" on:click=add_point>"＋"</button>
                    </div>
                    <Show when=move || !error.get().is_empty()>
                        <div class="error">{move || error.get()}</div>
                    </Show>
                </div>
            </Show>
        </div>
    }
}
