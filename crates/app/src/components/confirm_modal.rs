//! Confirmation modal: dimmed backdrop + card with the question and
//! «Cancel» / «Delete» buttons. Replaces window.confirm — does not block
//! the thread and behaves predictably inside the webview.

use leptos::prelude::*;

#[component]
pub fn ConfirmModal(
    /// Question text (static or reactive view, erased to AnyView).
    message: AnyView,
    /// Called on confirm.
    on_confirm: Callback<()>,
    /// Called on cancel («Cancel» button or backdrop click).
    on_cancel: Callback<()>,
) -> impl IntoView {
    view! {
        <div class="modal-overlay" on:click=move |_| on_cancel.run(())>
            <div class="modal card" on:click=move |ev| ev.stop_propagation()>
                <p>{message}</p>
                <div class="row modal-actions">
                    <button class="btn btn-ghost" on:click=move |_| on_cancel.run(())>"Отмена"</button>
                    <button class="btn btn-danger" on:click=move |_| on_confirm.run(())>"Удалить"</button>
                </div>
            </div>
        </div>
    }
}
