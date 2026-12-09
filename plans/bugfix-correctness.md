# BandLog — баги и корректность

## Context

После ревью MVP (Tauri 2 + Leptos + rusqlite) найдены баги корректности: сломанные FK/каскады, отсутствие транзакций, некорректная работа с датами/неделями, игнорируемые флаги, отсутствие проверок существования сущностей. Цель — исправить всё это без изменения публичного поведения UI (кроме явных багов), с тестами на каждый фикс.

## Фиксы

### 1. FK: включить `PRAGMA foreign_keys = ON` (critical)
- **Файл:** `crates/db/src/lib.rs` (`Database::open` / `open_in_memory`)
- rusqlite по умолчанию выключает FK → `ON DELETE CASCADE` в схеме не работает, `discard_workout` оставляет сеты-сироты.
- Фикс: `conn.execute_batch("PRAGMA foreign_keys = ON;")` после открытия, до миграций.
- Тест: discard_workout → сеты удалились.

### 2. Транзакции в мутациях сессии
- **Файл:** `crates/db/src/repo/workouts.rs`
- `add_set` (SELECT MAX(idx) + INSERT) — в транзакции; паттерн уже есть в `bands.rs::add_calibration` (`unchecked_transaction`).
- `update_set` — обёрнуть UPDATE + чтение в транзакцию (или просто UPDATE, он атомарен; транзакция нужна для consistency idx-вычисления — только add_set критичен).
- Тест: два add_set подряд дают idx 1, 2 (уже есть) + проверка что при ошибке расчёта нагрузки ничего не пишется.

### 3. `SetIntensityArgs.locked` — уважать флаг
- **Файл:** `crates/db/src/repo/workouts.rs::set_workout_intensity`
- Сейчас всегда пишет `locked=1, source='manual'`. Фикс: `intensity_locked = args.locked`, source остаётся 'manual'.
- UI (`today.rs`) уже шлёт `locked: true` — поведение не меняется.
- Тест: locked=false → intensity_locked=false, автоматика может перезаписать.

### 4. Даты и ISO-недели
- **Файл:** `crates/db/src/repo/analytics.rs`
- Проблема A: `strftime('%Y-W%W')` — не ISO-неделя, хотя DTO обещает «2026-W07». Фикс: `strftime('%G-W%V', ...)` (SQLite поддерживает ISO-неделю).
- Проблема B: `datetime('now', '-N days')` (UTC) сравнивается со строкой `started_at`, хранящейся в локальном времени с offset — сравнение строк на границах соврёт. Фикс: нормализовать через `datetime(started_at)` (SQLite сам учитывает offset и приводит к UTC) в каждом сравнении: `WHERE datetime(w.started_at) >= datetime('now', ?1)`.
- Тест: запись с offset '+03:00' попадает/не попадает в период корректно.

### 5. `delete_band` при ссылках из истории — блокировать (решение принято)
- **Файл:** `crates/db/src/repo/bands.rs`
- Сейчас жёсткий DELETE; после него `update_set` старого сета падает с `BandNotFound`.
- Фикс: перед DELETE проверить наличие ссылок через json_each: `EXISTS(SELECT 1 FROM set_entry s, json_each(s.bands_json) WHERE json_extract(j.value, '$.bandId') = ?1)` (bands_json хранится camelCase'ом — `bandId`). Если ссылки есть — `Error::Invalid("резинка используется в истории; архивируйте вместо удаления")`.
- Тест: удалить неиспользуемую — ок; удалить используемую — ошибка.

### 6. Проверки состояния сессий + подтверждение в UI (решение принято)
- **Файл:** `crates/db/src/repo/workouts.rs`
- `finish_workout`: не завершать повторно (иначе `finished_at` перезаписывается) — ошибка `Invalid` если уже завершена; проверить существование workout_id.
- `discard_workout`: проверить существование workout_id (ошибка `Invalid` иначе). Удаление завершённых **разрешено** на бэкенде.
- **UI** (`crates/app/src/views/today.rs`): перед `discard` — `web_sys` confirm-диалог («Удалить тренировку и все подходы?»); без подтверждения не удалять.
- Тесты: двойной finish → ошибка; finish/discard несуществующего id → ошибка.

### 7. Валидация `started_at`
- **Файл:** `crates/db/src/repo/workouts.rs::start_workout`
- Строка от клиента попадает в сортировку без проверки. Фикс: парсить через `chrono::DateTime::parse_from_rfc3339`, ошибка `Invalid` при мусоре; нормализовать к UTC при записи (или хранить как пришло, но валидировать). Выбор формата — согласуем с п.4 (хранить RFC3339 с offset — ок, если все сравнения нормализуются).

### 8. Мелочи (в том же проходе)
- Убрать `band_sel_to_json` (не используется) и `#[allow(dead_code)] fn _unused` в тестах `workouts.rs`.
- `Inventory::len` → добавить `is_empty` (clippy `len_without_is_empty`).
- Опечатка `tension_pasport` → `tension_passport` (приватный метод, не ломает API).
- `fmt_date` в `today.rs`: парсить через chrono вместо срезов строк (core уже зависит от chrono? проверить — chrono в db; в app добавить chrono или парсить в IPC-мосте). Если тянуть chrono в app дорого — оставить, но это не баг, а хрупкость; сделать опционально.

## Файлы

- `crates/db/src/lib.rs` — pragma
- `crates/db/src/repo/workouts.rs` — транзакции, locked, проверки, валидация started_at, чистка
- `crates/db/src/repo/analytics.rs` — ISO-неделя, нормализация datetime
- `crates/db/src/repo/bands.rs` — delete_band (по решению)
- `crates/core/src/domain/load.rs` — is_empty
- `crates/core/src/domain/band.rs` — опечатка
- `crates/app/src/views/today.rs` — fmt_date (опционально)

## Reuse

- Паттерн транзакции: `crates/db/src/repo/bands.rs::add_calibration`
- Ошибки домена: `bandlog_core::Error::Invalid` (уже используется в workouts.rs)
- chrono уже в зависимостях `bandlog-db` (`now_rfc3339`)

## Verification (выполнено)

- `cargo test --workspace` — 40 тестов (17 core + 23 db), 0 провалов
- `cargo clippy --workspace --all-targets` + `-p bandlog-app --target wasm32` — 0 предупреждений
- Ручная проверка (`cargo tauri dev`) — отложена на усмотрение владельца

## Решения (приняты)

1. delete_band — **блокировать с ошибкой**, если резинка есть в истории (архивация остаётся мягким путём).
2. discard_workout — **разрешить удаление завершённых**, но с confirm-диалогом в UI.