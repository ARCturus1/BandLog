//! Inventory: the band list, min–max spec, calibration, archive.

use bandlog_core::model::{BandDraft, BandView};
use leptos::prelude::*;
use leptos::task::spawn_local;

use crate::components::band_card::{BandCard, BandForm, BandFormCard};
use crate::components::confirm_modal::ConfirmModal;
use crate::ipc;
use crate::state::{BandsCtx, CtxReloadBands};

#[component]
pub fn InventoryView() -> impl IntoView {
    let bands: BandsCtx = use_context().expect("BandsCtx");
    let reload = use_context::<CtxReloadBands>().expect("CtxReloadBands");

    let (form_open, set_form_open) = signal(false);
    let form = RwSignal::new(BandForm::default());
    let (error, set_error) = signal(String::new());
    // Archive/restore operation errors — a separate slot from the form error
    // so a failed band mutation is never silently reported as done.
    let (action_error, set_action_error) = signal(String::new());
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
                Err(e) => set_error.set(e.to_string()),
            }
        });
    });

    let cancel_form = Callback::new(move |_| set_form_open.set(false));

    // Archive ("delete") a band — confirmation modal first.
    // Un-archiving ("Restore") is non-destructive — no confirmation.
    let (pending_band_del, set_pending_band_del) = signal(Option::<(String, String)>::None);

    let archive = move |b: BandView| {
        if b.archived {
            let reload = reload;
            let set_action_error = set_action_error;
            spawn_local(async move {
                match ipc::call::<_, ()>(
                    "archive_band",
                    &serde_json::json!({ "bandId": b.id, "archived": false }),
                )
                .await
                {
                    Ok(()) => set_action_error.set(String::new()),
                    Err(e) => set_action_error.set(format!("восстановление: {e}")),
                }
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
        let set_action_error = set_action_error;
        spawn_local(async move {
            match ipc::call::<_, ()>(
                "archive_band",
                &serde_json::json!({ "bandId": id, "archived": true }),
            )
            .await
            {
                Ok(()) => set_action_error.set(String::new()),
                Err(e) => set_action_error.set(format!("архивирование: {e}")),
            }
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

            <Show when=move || !action_error.get().is_empty()>
                <div class="error">{move || action_error.get()}</div>
            </Show>

            // New band form lives at the top; the edit form renders
            // inline inside the band card being edited (see BandCard).
            <Show when=move || form_open.get() && form.get().id.is_none()>
                <BandFormCard form=form error=error save=save cancel=cancel_form />
            </Show>

            <For
                each=move || bands.get()
                // The key includes the content: editing a band or adding a
                // calibration point rebuilds the card with up-to-date data.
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
