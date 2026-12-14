//! Confirmation modal: «Cancel» / «Delete» over the universal `Modal`.
//! Replaces window.confirm — does not block the thread and behaves
//! predictably inside the webview.

use leptos::prelude::*;

use super::modal::{Modal, ModalButton};

#[component]
pub fn ConfirmModal(
    /// Question text (static or reactive view, erased to AnyView).
    message: AnyView,
    /// Called on confirm.
    on_confirm: Callback<()>,
    /// Called on cancel («Отмена» button or backdrop click).
    on_cancel: Callback<()>,
) -> impl IntoView {
    view! {
        <Modal
            message=message
            on_backdrop=on_cancel
            buttons=vec![
                ModalButton::new("Отмена", "btn btn-ghost", on_cancel),
                ModalButton::new("Удалить", "btn btn-danger", on_confirm),
            ]
        />
    }
}
