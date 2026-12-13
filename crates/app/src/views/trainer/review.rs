//! Логика драфт-подходов экрана «Итог упражнения»: загрузка из БД и запись
//! в тренировку. Сам компонент — в `components::review`.

use leptos::prelude::*;
use leptos::task::spawn_local;

use bandlog_core::domain::load::BandSel;
use bandlog_core::model::{SetDraft, SetDraftView, SetView, StartWorkoutArgs, WorkoutView};

use crate::ipc;

/// Редактируемый драфт-подход на экране «Итог упражнения». Сигналы создаются
/// один раз при загрузке драфтов и читаются при сохранении («Готово»).
#[derive(Clone)]
pub struct SetEdit {
    pub id: String,
    pub reps: RwSignal<u16>,
    pub weight: RwSignal<f64>,
    pub rir: RwSignal<u8>,
    pub use_band: RwSignal<bool>,
    pub stretch: RwSignal<f64>,
    pub picked: RwSignal<Vec<String>>,
}

/// Собрать редактируемые подходы из драфтов, полученных из БД.
pub fn load_drafts(list: Vec<SetDraftView>) -> Vec<SetEdit> {
    list.into_iter()
        .map(|d| SetEdit {
            id: d.id,
            reps: RwSignal::new(d.reps),
            weight: RwSignal::new(d.weight_kg.unwrap_or(0.0)),
            rir: RwSignal::new(2u8),
            use_band: RwSignal::new(!d.bands.is_empty()),
            stretch: RwSignal::new(d.bands.first().map(|b| b.stretch_pct).unwrap_or(60.0)),
            picked: RwSignal::new(d.bands.iter().map(|b| b.band_id.clone()).collect()),
        })
        .collect()
}

/// «Готово»: записать драфт-подходы в активную тренировку (либо создать новую)
/// и очистить драфты упражнения.
#[allow(clippy::too_many_arguments)]
pub fn finish_review(
    exercise_id: String,
    edits: Vec<SetEdit>,
    reviewing: RwSignal<bool>,
    saving_set: RwSignal<bool>,
    reps: RwSignal<u32>,
    sets_saved: RwSignal<u32>,
    reset_seq: RwSignal<u32>,
    info: RwSignal<String>,
    error_msg: RwSignal<String>,
) {
    if saving_set.get_untracked() {
        return;
    }
    saving_set.set(true);
    spawn_local(async move {
        // Активная тренировка, либо создаём новую.
        let workout_id = match ipc::get::<Option<WorkoutView>>("get_active_workout").await {
            Ok(Some(w)) => Some(w.id),
            Ok(None) => None,
            Err(e) => {
                error_msg.set(format!("сессия: {e}"));
                saving_set.set(false);
                return;
            }
        };
        let workout_id = match workout_id {
            Some(id) => id,
            None => match ipc::call::<_, WorkoutView>(
                "start_workout",
                &serde_json::json!({ "args": StartWorkoutArgs::default() }),
            )
            .await
            {
                Ok(w) => w.id,
                Err(e) => {
                    error_msg.set(format!("старт тренировки: {e}"));
                    saving_set.set(false);
                    return;
                }
            },
        };
        let mut saved = 0u32;
        for e in &edits {
            let n = e.reps.get_untracked();
            if n == 0 {
                continue;
            }
            let w = e.weight.get_untracked();
            let use_band_v = e.use_band.get_untracked();
            let stretch_v = e.stretch.get_untracked();
            let picked_ids = e.picked.get_untracked();
            let rir_v = e.rir.get_untracked();
            let draft = SetDraft {
                workout_id: Some(workout_id.clone()),
                exercise_id: exercise_id.clone(),
                weight_kg: if w > 0.0 { Some(w) } else { None },
                bands: if use_band_v {
                    picked_ids
                        .iter()
                        .map(|id| BandSel {
                            band_id: id.clone(),
                            stretch_pct: stretch_v,
                        })
                        .collect()
                } else {
                    vec![]
                },
                stretch_at_bottom_pct: 0.0,
                reps: n,
                rir: Some(rir_v),
                tempo_ecc: None,
                rest_sec: None,
                note: Some("Тренер: камера".into()),
            };
            match ipc::call::<_, SetView>("add_set", &serde_json::json!({ "draft": draft }))
                .await
            {
                Ok(_) => saved += 1,
                Err(e) => error_msg.set(format!("сохранение подхода: {e}")),
            }
        }
        let _ = ipc::call::<_, ()>(
            "clear_set_drafts",
            &serde_json::json!({ "exerciseId": exercise_id }),
        )
        .await;
        saving_set.set(false);
        reviewing.set(false);
        reps.set(0);
        sets_saved.set(0);
        reset_seq.update(|s| *s += 1);
        info.set(if saved > 0 {
            format!("Упражнение сохранено: {saved} подх.")
        } else {
            "Упражнение завершено.".into()
        });
    });
}
