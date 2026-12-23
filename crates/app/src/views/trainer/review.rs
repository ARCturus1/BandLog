//! Draft-set logic of the "Exercise summary" screen: loading from the DB and writing
//! into the workout. The component itself lives in `components::review`.

use leptos::prelude::*;
use leptos::task::spawn_local;

use bandlog_core::domain::load::BandSel;
use bandlog_core::model::{SetDraft, SetDraftView, SetView, StartWorkoutArgs, WorkoutView};

use crate::ipc;

/// An editable draft set on the "Exercise summary" screen. Signals are created
/// once when loading the drafts and read when saving ("Done").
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

/// Build editable sets from the drafts received from the DB.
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

/// "Done" early-exit path: when no draft set has reps, there is nothing to
/// write into the workout, so clear the exercise's drafts and close the screen
/// WITHOUT creating a (empty) workout. Returns `true` when the exit was taken.
#[allow(clippy::too_many_arguments)]
async fn finish_no_sets(
    exercise_id: &str,
    edits: &[SetEdit],
    saving_set: RwSignal<bool>,
    reviewing: RwSignal<bool>,
    reps: RwSignal<u32>,
    sets_saved: RwSignal<u32>,
    reset_seq: RwSignal<u32>,
    info: RwSignal<String>,
) -> bool {
    if edits.iter().any(|e| e.reps.get_untracked() > 0) {
        return false;
    }
    // Best-effort cleanup: if the clear fails the (zero-rep) drafts simply
    // remain — no data loss and nothing user-visible to report.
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
    info.set("Упражнение завершено: подходов нет — тренировка не создавалась.".into());
    true
}

/// "Done": write the draft sets into the active workout (or create one)
/// and clear the exercise's drafts.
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
        // No sets with reps — do not create a workout at all (it would end up
        // empty); the helper clears the drafts and closes the screen.
        if finish_no_sets(
            &exercise_id,
            &edits,
            saving_set,
            reviewing,
            reps,
            sets_saved,
            reset_seq,
            info,
        )
        .await
        {
            return;
        }
        // The active workout, or create a new one.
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
        // Build every draft first, then persist them as ONE transaction:
        // a partial failure must not lose the counted reps, and on error the
        // drafts stay in the DB so the user can fix the sets and retry.
        let mut drafts: Vec<SetDraft> = Vec::new();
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
            drafts.push(SetDraft {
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
            });
        }
        let saved = match ipc::call::<_, Vec<SetView>>(
            "save_all_sets",
            &serde_json::json!({ "drafts": drafts }),
        )
        .await
        {
            Ok(list) => list.len() as u32,
            Err(e) => {
                // Nothing was persisted (single transaction): keep the screen
                // open and the drafts intact so the user can retry.
                error_msg.set(format!("сохранение подходов: {e}"));
                saving_set.set(false);
                return;
            }
        };
        // The sets are persisted — now the drafts can be cleared.
        // Best-effort: a failed clear leaves stale drafts that reappear on the
        // next visit; the workout itself is already saved.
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
