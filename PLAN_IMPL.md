# BandLog — план реализации по plan.md

Реализация MVP из `plan.md` (Tauri 2 + Leptos CSR + rusqlite, всё на Rust).
Окружение проверено: rustc 1.100, trunk, cargo-tauri, wasm32-unknown-unknown, webkit2gtk-4.1/libsoup-3.0/GTK3 — всё на месте.

## Структура (workspace)

```text
BandLog/
├─ Cargo.toml              # [workspace]: core, db, app, src-tauri
├─ crates/
│  ├─ core/                # ЧИСТЫЙ Rust (serde only) — домен, ни tauri/leptos/rusqlite
│  │  └─ src/
│  │     ├─ domain/{band,load,intensity}.rs   # tension_at, compute(), RIR→интенсивность
│  │     ├─ model.rs       # общие DTO: BandView, SetDraft/SetView, WorkoutView, Intensity...
│  │     └─ stats.rs       # e1RM, тоннаж, load_factor
│  ├─ db/                  # rusqlite (bundled) + refinery-миграции + репозитории
│  │  └─ src/{migrations/,repo/}.rs
│  └─ app/                 # Leptos 0.8 CSR (wasm32) + JS-shim для invoke
│     ├─ index.html        # window.__ipc__ shim (__TAURI__.core.invoke)
│     ├─ Trunk.toml, src/style.css (тёмная тема, без Node/Tailwind)
│     └─ src/{main,app,ipc,state}.rs, views/, components/
└─ src-tauri/              # нативный бинарь: commands/, AppState(Mutex<Connection>)
   └─ tauri.conf.json      # withGlobalTauri=true, devUrl :1420, trunk в beforeDev/Build
```

## 1. crates/core — домен (задача №1)

- **BandSpec::tension_at(pct)** — калибровка (точки stretch→kg) с линейной интерполяцией и экстраполяцией; без калибровки — линейно от паспорта `min_kg@0% .. max_kg@max_stretch`.
- **compute(LoadInput, Inventory) → LoadResult** — `working_load_kg` (резинки в пике), `peak_load_kg` (вес+резинка), `bottom_load_kg`, суммы паспортов.
- **Intensity** (Light/Moderate/Heavy) + IntensitySource (Manual/Inferred/Default), `from_rir` (≤1→Heavy, ≤3→Moderate), `load_factor` (1.0/0.6/0.25), `infer()`.Manual никогда не перезаписывается (флаг locked в БД).
- DTO с `#[serde(rename_all="camelCase")]` — единые типы в обоих процессах, без ts-rs.
- Unit-тесты: интерполяция на границах 0%/100%/за границами, сумма 2–3 резинок, гибрид weight=None, пустой список, дубль band_id, классификация по RIR.

## 2. crates/db (задача №2)

Схема из плана (band, band_calibration, exercise, workout, set_entry, measurement) + миграция 0002 c `intensity/intensity_source/intensity_locked` (как в §«интенсивность»). Референс-силовые упражнения сидируются при init.
Репозитории: bands, exercises, workouts, sets, analytics (недельный баланс интенсивностей, дашборд). Расчёт нагрузки выполняется при вставке сета, `working_load_kg/peak_load_kg/bottom_load_kg` кэшируются в строке (история не «поезжает»).
Тесты репозиториев на `Connection::in_memory()`.

## 3. src-tauri — команды (задача №3)

Тонкий слой: сериализация → домен → транзакция.
- Инвентарь: `list_bands`, `save_band`, `archive_band`, `add_calibration`
- Упражнения: `list_exercises`, `save_exercise`
- Сессия: `start_workout`, `get_active_workout`, `add_set` (сервер пересчитывает нагрузку), `update_set`, `delete_set`, `finish_workout`, `discard_workout`, `set_workout_intensity`
- История/аналитика: `list_workouts` (фильтр по интенсивности), `workout_detail`, `exercise_history`, `dashboard(range_days)` (тоннаж, баланс тяж/сред/лёгкий по неделям)
- Валидация: serde + `deny_unknown_fields` на drafts; capabilities — только `core:default`.

## 4. crates/app — Leptos UI (задача №4)

IPC-мост: JS-shim в index.html + типизированный `ipc::call<C,R>` (serde_wasm_bindgen).
Экраны (тёмная тема, чистый CSS, mobile-first):
- **Сегодня** — старт/финиш тренировки, выбор интенсивности (сегмент-контрол L/M/H: зелёный/янтарный/красный), список упражнений, лог подходов
- **SetEditor** — сердце: reps ±, RIR крупными кнопками, чекбокс «резинка», BandPicker, ползунок растяжения с пресетами 30/50/70/90%, **живое превью кг локальным `compute()`** (тот же код, что на бэкенде — ноль IPC на ползунке)
- **Инвентарь** — CRUD резинок, паспорт от–до, калибровочные точки
- **Упражнения** — каталог + свои
- **История** — список тренировок с цветными бейджами интенсивности → карточка с сетами
- **Аналитика** — тоннаж, недельный баланс интенсивностей (CSS-бары, без тяжёлых график-библиотек в MVP)
- Роутинг leptos_router; кэш инвентаря в Signal-контексте; мутации через spawn_local +乐观ный апдейт с откатом по ошибке.

## 5. Сборка и проверка (задача №5)

- `cargo test` (core + db, нативно)
- `trunk build` (wasm ≤ бюджет)
- `cargo check -p` для src-tauri; иконки сгенерирую через PIL
- Удалю временный `src/main.rs` и старый корневой Cargo.toml (перевод в workspace)

## Объём вне MVP (по плану — v2, не делаю сейчас)

Программы/шаблоны тренировок, экспорт/бэкап, калибратор-мастер, мобильная сборка APK, подсказки-рекомендации по восстановлению, plotters-графики.

## Проверка после сборки

`cargo tauri dev` — окно с Leptos-интерфейсом, end-to-end: старт тренировки → подход с резиной → сохранённая расчётная нагрузка → история/аналитика.