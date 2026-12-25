//! Pre-start confirmation dialog over the universal `Modal`: explains that
//! the recording begins once the whole body is in frame (plus a short count)
//! after pressing «ОК» and advises calibrating the exercise the first time.

use leptos::prelude::*;

use crate::components::modal::{Modal, ModalButton};

#[component]
pub fn StartModal(on_ok: Callback<()>, on_calibrate: Callback<()>, hint: String) -> impl IntoView {
    // The body is built outside the attribute: a nested `view!` with a method
    // call inside `message=` is not parsed correctly by the outer macro.
    let message = view! {
        <>
            <p>"Запись начнётся, когда всё тело будет в кадре, и через 5 секунд после этого."</p>
            <p class="muted small" style="margin-top:8px">
                "Совет: в первый раз выполните калибровку упражнения — она подберёт \
                 углы под вашу амплитуду движений."
            </p>
            <p class="muted small" style="margin-top:8px">
                "Как встать: "{hint}
            </p>
        </>
    }
    .into_any();

    view! {
        <Modal
            title="Запись упражнения".to_string().into_any()
            message=message
            buttons=vec![
            ModalButton::new("ОК", "btn btn-primary", on_ok),
            ModalButton::new("Калибровать", "btn", on_calibrate),
        ]
        />
    }
}
