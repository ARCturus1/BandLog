//! Модальное окно подтверждения: затемняющая подложка + карточка с
//! вопросом и кнопками «Отмена» / «Удалить». Заменяет window.confirm —
//! не блокирует поток и предсказуемо работает в webview.

use leptos::prelude::*;

#[component]
pub fn ConfirmModal(
    /// Текст вопроса.
    message: String,
    /// Вызывается при подтверждении.
    on_confirm: Callback<()>,
    /// Вызывается при отмене (кнопка «Отмена» или клик по подложке).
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