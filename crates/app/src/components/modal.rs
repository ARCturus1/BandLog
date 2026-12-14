//! Universal modal window: dimmed backdrop + card with an optional title,
//! a message and a configurable set of buttons. The base for `ConfirmModal`
//! and any other dialog — new modals should reuse it instead of duplicating
//! the overlay/card markup.

use leptos::prelude::*;

/// One button of a modal: label, CSS classes and the click callback.
#[derive(Clone)]
pub struct ModalButton {
    pub label: String,
    pub class: String,
    pub on_click: Callback<()>,
}

impl ModalButton {
    pub fn new(label: impl Into<String>, class: impl Into<String>, on_click: Callback<()>) -> Self {
        Self {
            label: label.into(),
            class: class.into(),
            on_click,
        }
    }
}

#[component]
pub fn Modal(
    /// Heading at the top of the card (optional).
    #[prop(optional, into)]
    title: Option<AnyView>,
    /// Main message of the dialog.
    message: AnyView,
    /// Buttons at the bottom of the card, rendered left to right.
    buttons: Vec<ModalButton>,
    /// Backdrop click — closes the dialog (optional; when absent, the
    /// backdrop is inert).
    #[prop(optional, into)]
    on_backdrop: Option<Callback<()>>,
) -> impl IntoView {
    view! {
        <div
            class="modal-overlay"
            on:click=move |_| {
                if let Some(cb) = &on_backdrop {
                    cb.run(());
                }
            }
        >
            // stop_propagation: clicks on the card must not reach the backdrop.
            <div class="modal card" on:click=move |ev| ev.stop_propagation()>
                {title.map(|t| view! { <div class="modal-title">{t}</div> })}
                <p>{message}</p>
                <div class="row modal-actions">
                    {buttons
                        .into_iter()
                        .map(|b| {
                            let label = b.label;
                            let class = b.class;
                            let on_click = b.on_click;
                            view! {
                                <button class=class on:click=move |_| on_click.run(())>{label}</button>
                            }
                        })
                        .collect::<Vec<_>>()}
                </div>
            </div>
        </div>
    }
}
