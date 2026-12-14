# BandLog — ревью проекта: находки и производительность

Дата: 2026-12-14. Ревью статическое + `cargo check` / `cargo clippy` / `cargo test`.
Объём: 7 608 строк Rust (`crates/*`, `src-tauri/src`), 817 строк CSS, 6 миграций.
Ветки и коммиты не трогались.

Разделы: **A. Что уже хорошо** · **B. Performance-находки** (это тот блок, который
правим) · **C. Не-perf находки** (зафиксированы, не правятся в этом проходе).

---

## A. Что уже хорошо (не трогать)

- Слоистая архитектура: `core` (чистый домен, без I/O) → `db` → `app` (wasm) /
  `src-tauri` (тонкий слой команд). Циклов и нарушенных зависимостей нет.
- Расчёт нагрузки считается на бэкенде при записи и кэшируется в `set_entry`
  (`working/peak/bottom_load_kg`) — история не «поезжает» при пересборке модели резинки.
- Превью в `crates/app/src/components/set_fields.rs` считает тем же `core::compute()`,
  что и бэкенд → цифра на экране = цифра в БД, 0 IPC на движение ползунка.
- 64 теста в `core` (31) + `db` (33), refinery-миграции, `PRAGMA foreign_keys = ON`,
  каскады проверены тестом.
- `deny_unknown_fields` на всех draft-DTO, единые типы через IPC без кодогенерации.
- `crates/core/src/rep_counter.rs` — конечный автомат с гистерезисом, отделён от браузера,
  тестируется синтетикой.
- `crates/pose/src/lib.rs`: переиспользуемый входной тензор (`Array4` заполняется inplace),
  заимствованный `TensorRef` — нет аллокации 0.4 МБ на кадр.

---

## B. Performance-находки

### B1. Все 27 Tauri-команд синхронные → выполняются на main thread
`src-tauri/src/commands.rs` — ни одной `async fn`. По докам Tauri v2 команда без `async`
идёт на главном потоке; `pose_frame` (инференс MoveNet на CPU, десятки мс) блокирует
event loop окна. На десктопе — фризы окна во время съёмки, на Android — дёрганье WebView.
CPU-bound работу нельзя просто «переложить на async-рантайм» — нужен блокирующий пул.
→ `async fn` для всех команд + `tauri::async_runtime::spawn_blocking` для `pose_frame`.

### B2. ONNX-сессия поднимается при старте приложения всегда
`src-tauri/src/lib.rs:29` — `PoseDetector::new()` выполняется в `setup()`, даже если
вкладка «Тренер» не открывалась: загрузка ONNX-модели и инициализация окружения
ORТ платят за это каждый запуск (на телефоне это заметный холодный старт).
→ ленивое создание при первом `pose_frame`.

### B3. `js_sys::eval` в горячем цикле детекции
`crates/app/src/views/trainer/camera.rs:next_frame()` и `sleep_ms()` собирают Promise
строкой: `js_sys::eval("new Promise(r => setTimeout(r, 8))")` — парсинг JS-строки каждый
кадр (~40-120 раз/с). Плюс это требует `unsafe-eval` и сломается при любой включённой CSP.
→ `js_sys::Promise::new` + `Window::set_timeout_with_callback_and_timeout_and_arguments_0`.

### B4. Транспортировка кадра: лишний payload в 2-3 раза больше нужного
Путь кадра: `canvas.to_data_url("image/jpeg")` (дефолт Chrome q≈0.92) → `split_once(',')`
→ base64-строка (+33% к bytes) → JSON → IPC → `base64::decode` → `image::load_from_memory`.
Модель всё равно сжимает вход до 192×192, а `CAPTURE_W = 320`
(`crates/app/src/views/trainer/camera.rs:46`). Итого на кадр: дорогое JPEG-кодирование
q0.92, base64, экранирование JSON, копирование через мост, base64-декод.

Важно: «сырой» IPC (`tauri::ipc::Request` + `InvokeBody::Raw`) на этой версии **не
вариант** — в исходниках `tauri-2.13.0` (`src/ipc/mod.rs:55`) прямо сказано:
> On Android, `InvokeBody::Raw` is not supported. The enum will always contain `InvokeBody::Json`.

То есть raw-IPC сломал бы камеру именно на Android — главном целевом экране.
→ Уменьшать сам payload: `CAPTURE_W 320 → 256` и `toDataURL('image/jpeg', 0.7)`.
Для входа 192² это практически без потерь точности, а base64+JSON-слой становится
в ~3 раза меньше на обеих платформах.

### B5. Нет ограничения частоты инференса (backpressure)
`crates/app/src/views/trainer/detection.rs` — цикл ждёт `pose_frame` на каждый
представленный кадр видео. Частота = 1/(захват+кодирование+IPC+декод+инференс+отрисовка).
Кадровая очередь растёт быстрее, чем успевает конвейер → лишние траты CPU/батареи,
а FPS в UI показывает не реальную частоту детекции. Для счётчика повторений 30 FPS
избыточно (повторение всегда > 500 мс).
→ минимальный интервал между инференсами + честный подсчёт FPS.

### B6. `list_workouts` — 3 коррелированных подзапроса на каждую строку (N+1)
`crates/db/src/repo/workouts.rs:271-283`: `COUNT(*)`, `SUM(...)`, `AVG(...)` по
`set_entry` вычисляются отдельным сканом для каждой тренировки в выдаче.
→ один `LEFT JOIN set_entry ... GROUP BY w.id`.

### B7. `dashboard` — 6 проходов по таблицам вместо 2
`crates/db/src/repo/analytics.rs:14-31`: четыре независимых скалярных подзапроса
(`COUNT(workout)`, `COUNT(set_entry)`, `SUM`, `AVG`), каждый со своим сканом
`workout`/`set_entry`, плюс отдельные `prepare` на e1RM и недели.
→ агрегаты одним `LEFT JOIN ... GROUP BY`, e1RM и недели как раньше.

### B8. `save_band` / `save_exercise` перечитывают всю таблицу ради одной строки
`crates/db/src/repo/bands.rs:64` и `crates/db/src/repo/exercises.rs:52` после upsert
делают `list_bands(conn, true)?` / `list_exercises(conn, true)?` — полный скан таблицы
со `json_group_array` по калибровке на каждую резинку, чтобы найти свою строку.
→ точечный `SELECT ... WHERE id = ?1`.

### B9. Инвентарь для расчёта строки строится из всех резинок
`crates/db/src/util.rs:9` `build_inventory` грузит ВСЕ резинки (включая архивные) с
JSON-агрегацией калибровки — на каждый `add_set`/`update_set`. А нужен только набор
резинок из самого подхода.
→ загрузка только упомянутых в `draft.bands` id (`WHERE id IN (...)`).

### B10. Нет индексов под основные запросы
`crates/db/migrations/V1__init.sql` даёт только `idx_sets_workout(workout_id)` и
`idx_sets_exercise(exercise_id, workout_id)`. Не индексированы: сортировка и диапазоны
по `workout.started_at`, поиск активной сессии (`finished_at IS NULL ... ORDER BY
started_at`), `MAX(idx) WHERE workout_id AND exercise_id`, порядок драфтов.
→ миграция `V7` с индексами.

### B11. Нет WAL / busy_timeout
`crates/db/src/lib.rs:enable_fk` ставит только `PRAGMA foreign_keys`. Для Android
(частые убийления процесса, одна БД под мьютексом) journal mode и таймаут ожидания
влияют на надёжность и пропускную способность записей.
→ `journal_mode = WAL`, `synchronous = NORMAL`, `busy_timeout`.

### B12. `image`-конверсия лишней копией и двойная аллокация в декоде
`crates/pose/src/lib.rs`: `img.to_rgb8()` копирует уже RGB8-буфер (jpeg де codes в
RGB8), а `decode()` возвращает `Vec<(f32,f32,f32)>`, который затем пересобирается в
`Vec<KeyPoint>` — два прохода и два буфера вместо одного.
→ `into_rgb8()` и один проход.

### B13. `[profile.release] opt-level = "z"` действует и на нативный hot path
`Cargo.toml` — workspace-профиль: `opt-level = "z"` оптимизирует по размеру и нативный
ONNX-препроцессинг (`letterbox_into` — буквально пиксельный цикл), декод JPEG, base64.
Размер APK купается скоростью именно в самом горячем коде.
→ `opt-level = 3` в workspace-профиле; WASM это не затрагивает — trunk сам ставит
`opt-level = "z"` (`crates/app/Trunk.toml [build.opt]`).

### B14. Пер-кадровые мелочи в цикле
`serde_json::json!` для аргументов, `exercise_id.clone()` на каждый автосейв подхода,
`detector.set_thresholds(...)` читает сигналы каждый кадр. Мелочь на кадр, но это
единственный по-настоящему горячий цикл приложения.

---

## C. Не-perf находки (зафиксированы, в этом проходе не правятся)

### C1. Корректность
- **Light недостижим из RIR.** UI даёт RIR `0,1,2,3`, где 3 подписан «3+»
  (`set_fields.rs:119`, `set_readonly.rs:45`), но `core/src/domain/intensity.rs:47-52`:
  `rir <= 3.0 → Moderate`, Light только при `> 3.0`. Закреплено тестом
  (`from_rir(3.0) == Moderate`). Лёгкие подходы помечаются средними → недельный
  `load_score` завышен.
- **Потеря повторений в «Тренере».** `trainer/review.rs:110-127`: цикл `add_set` может
  упасть на всех N подходах, а `clear_set_drafts` вызывается безусловно (`let _ = ...`)
  → драфты удалены, в тренировку ничего не записано. Плюс N IPC-раунд-трипов вместо
  одной транзакции: обрыв на середине = половина подхода записана.
- **Ошибки IPC молча глотаются в 10 местах.** `let _ = ipc::call(...)` в
  `today.rs:85,118,140`, `history.rs:83,104`, `inventory.rs:97,115`,
  `trainer/mod.rs:260,291`, `trainer/review.rs:123`. Пользователь видит «сохранено»,
  а `finish_workout` / `delete_set` / `set_workout_intensity` / `archive_band` могли
  вернуть ошибку.
- **`IpcError` написан и не используется.** `core/src/error.rs:13-27` — сериализуемый
  enum с `From<Error>`, а команды возвращают `Result<T, String>`
  (`commands.rs:16`). Фронт получает голоую строку и не отличает «не найдено» от
  «невалидные данные».
- **Доменной валидации нет.** `save_band` примет `min_kg = 20, max_kg = 5` →
  `BandSpec::tension_passport` даёт отрицательный наклон (натяжение *падает* при
  растяжении); пустое `name` проходит; `stretch_pct` нигде не зажимается в обещанные
  0..=120.
- **Битый JSON тихо превращается в «резинок не было»**: `util.rs:21`,
  `analytics.rs:104`, `drafts.rs:15`, `bands.rs:39` — `from_str(...).unwrap_or_default()`.
  Тоннаж и пиковая нагрузка занижаются без признака ошибки.
- **Мутирующие операции по несуществующему id.** `set_workout_intensity`
  (`workouts.rs:196`) → UPDATE 0 строк → `workout_detail` падает с сырым
  `sqlite: query returned no rows`. `archive_band`, `delete_set`, `archive_exercise` —
  «успех» при 0 затронутых строк.
- **`intensity_source='inferred'` и `intensity_locked` — мёртвые поля.** Схема разрешает
  `'inferred'`, но никто его не пишет; `locked` пишется и нигде не читается: обещанного
  «Manual никогда не перезаписывается» в коде нет.
- **`dashboard` смешивает завершённые и незавершённые.** `workouts_count`,
  `sets_count`, `total_volume_kg`, `avg_rir` считаются без `finished_at IS NOT NULL`,
  а `weekly` — только по завершённым → цифры карточки не сходятся с суммой баров.
- **`started_at` от клиента участвует в выборе активной тренировки.**
  `get_active_workout` сортирует по `started_at DESC`; «вчерашний» `started_at` даёт
  новую тренировку, но активной остаётся прежняя.
- **Формула e1RM в двух местах.** `core/src/stats.rs:4` `e1rm()` не вызывается нигде,
  реальная формула хардкодом в SQL (`analytics.rs:44`).
- **История упирается в 100 записей** (`history.rs:28`, `limit: Some(100)`, offset
  не используется, «загрузить ещё» нет).

### C2. Схема
- Нет `UNIQUE(workout_id, exercise_id, idx)` у `set_entry` и `UNIQUE(exercise_id, idx)`
  у `set_draft` — защита только «SELECT MAX + INSERT» в `unchecked_transaction`.
- Таблица `measurement` — 0 использований в коде; `equipment` без CHECK (в отличие от
  `intensity`).

### C3. Инженерка и сборка
- **CI нет вообще** (`.github` отсутствует). `cargo test` / `clippy` / `trunk build` —
  только руками. Clippy сейчас даёт 3 warning'а: `type_complexity` ×2
  (`trainer/catalog.rs:182,200`) + предупреждение в `bandlog-core`.
- **`ort = "2.0.0-rc.15"`** — прод-приложение на release-candidate; `rusqlite` закреплён
  `=0.40.0`. Нет `cargo audit`/`cargo deny`.
- **9.4 МБ `crates/pose/models/movenet.onnx` лежит в git обычным blob'ом**, без LFS, и
  вкомпонован в бинарь через `include_bytes!` (`pose/src/lib.rs:14`) — постоянно в RAM.
  Вынос в asset/résource меняет упаковку Android (`jniLibs`/`assets`) и без проверки на
  device не делается.
- **`security.csp: null`** в `tauri.conf.json` + `withGlobalTauri: true` = весь Tauri API
  доступен любому скрипту на странице. Сейчас спасает только то, что Leptos экранирует
  текст и `inner_html` не используется нигде. Плюс B3 (`js_sys::eval`) конфликтует с CSP.
- **`panic = "abort"`** в `[profile.release]` — panic внутри команды убивает приложение
  вместо ошибки IPC.
- **IPC stringly-typed**: имена команд и ключи (`"workoutId"`, `"setId"`, `"exerciseId"`)
  разбросаны по 20+ местам через `serde_json::json!({...})` и к сигнатурам команд
  компилятором не привязаны. Опечатка в `"setId"` → рантайм-ошибка.
- **Тесты**: в `pose` — 0 (`letterbox_into` и `decode` — чистые функции, единственное
  место, где можно сломать углы скелета), в `src-tauri` — 0, в `app` — 0.
- **Нет LICENSE** (в README: «no license chosen yet»), нет `rustfmt.toml`.
- `target/` = 36 ГБ, `apk/` = 730 МБ на диске (оба gitignored).
- Крупные компоненты: `trainer/mod.rs` 539 строк (21 сигнал + 6 `Effect`), `today.rs`
  338 строк. Хрупкий ключ `For` в `today.rs`: `format!("{name}:{}", sets.len())`.
- `plans/bugfix-correctness.md` — полностью выполненный план лежит в репо как живой
  документ.

---

## D. Сделано

Все performance-находки из раздела B закрыты. Файлы: `src-tauri/src/{lib,commands}.rs`,
`crates/pose/src/lib.rs`, `crates/app/src/views/trainer/{camera,detection,catalog}.rs`,
`crates/db/src/{lib,util}.rs`, `crates/db/src/repo/{bands,exercises,workouts,analytics}.rs`,
`crates/db/migrations/V7__perf_indexes.sql`, `Cargo.toml`.

| # | Что сделано |
|---|---|
| B1 | Все 27 команд → `async fn`; `pose_frame` → `spawn_blocking` (+ base64-декод внутрь блока). Main thread больше не блокируется. |
| B2 | `PoseSlot::{Uninit, Failed, Ready}` — сессия ORТ строится при первом `pose_frame`, ошибка запомняется (не повторять инициализацию на каждом кадре). |
| B3 | `js_sys::eval` → `timeout_promise()` на `js_sys::Promise::new` + `set_timeout_with_callback_and_timeout_and_arguments_0`. |
| B4 | `CAPTURE_W 320 → 256`, `to_data_url_with_type_and_encoder_options('image/jpeg', 0.7)`. |
| B5 | `MIN_INFER_INTERVAL_MS = 36` — кадр пропускается, если конвейер не успевает; FPS считается по реальным инференсам, а не по итерациям цикла. |
| B6 | `list_workouts`: `LEFT JOIN set_entry ... GROUP BY w.id` вместо 3 коррелированных подзапросов. |
| B7 | `dashboard`: COUNT/SUM/AVG одним проходом по JOIN вместо 4 подзапросов. |
| B8 | `band_detail` / `exercise_detail` — точечный `SELECT` после upsert вместо полного скана таблицы. |
| B9 | `build_inventory_for` грузит только резинки из `draft.bands`; старый `build_inventory` удалён как ставший мёртвым. |
| B10 | Миграция V7. |
| B11 | `configure_pragmas`: `foreign_keys`, `journal_mode=WAL`, `synchronous=NORMAL`, `busy_timeout=5000`. |
| B12 | `img.into_rgb8()` вместо `to_rgb8()`; `decode` пишет `Vec<KeyPoint>` напрямую (один проход, один буфер). |
| B13 | `opt-level = 3` в workspace-профиле + `opt-level = "z"` только для `bandlog-app`. |
| B14 | Пороги/флаги в цикле читаются через `get_untracked()`. |

Попутно закрыт C3-пункт про clippy: устранены `type_complexity` ×2
(`catalog.rs`, добавлены алиасы `SideReading`/`SidePair`) и `bool_comparison`
(`rep_counter.rs`) — clippy теперь чистый.

### Проверка

- `cargo test --workspace` — 65 тестов (31 core + 34 db), 0 провалов.
  Добавлен регрессионный тест `dashboard_separates_workout_count_from_set_aggregates`
  (тренировка без подходов не даёт тоннажа и не участвует в `avg_rir`).
- `cargo clippy --workspace --all-targets` — 0 предупреждений.
  `cargo clippy -p bandlog-app --target wasm32-unknown-unknown` — 0 предупреждений.
- `cargo fmt --all --check` — чисто.
- `cargo check --release -p bandlog-core -p bandlog-db -p bandlog-pose` — собирается.
- `trunk build --release` — собирается.
- Индексы проверены через `EXPLAIN QUERY PLAN` (временный тест удалён после проверки):
  - активная сессия → `SCAN workout USING INDEX idx_workout_active`
  - `MAX(idx)` → `SEARCH set_entry USING COVERING INDEX idx_sets_exercise_workout`
  - драфты → `SEARCH set_draft USING INDEX idx_drafts_exercise_idx`
- PRAGMA проверены на файловой БД (в in-memory WAL — no-op): `journal_mode=wal`,
  `synchronous=1` (NORMAL), `busy_timeout=5000`, `foreign_keys=1`.

### Что проверка показала и изменило решение

1. **Raw IPC не вариант.** В `tauri-2.13.0` (`src/ipc/mod.rs:55`) прямо: «On Android,
   `InvokeBody::Raw` is not supported». Перевод кадра на `tauri::ipc::Request` сломал бы
   камеру на Android — главном целевом экране. Поэтому B4 решается уменьшением самого
   payload, а не сменой транспорта.
2. **Два индекса из первого варианта V7 убраны.** `EXPLAIN QUERY PLAN` показал, что
   `workout(started_at)` не используется в `list_workouts` (группировка по `w.id`
   принуждает к temp B-tree), а фильтр по дате в `dashboard` в принципе не индексируем —
   там `datetime(started_at) >= ...`, то есть функция на столбце. Индексируемым фильтр
   станет только после приведения `started_at` к UTC на записи (это C1, изменение модели
   данных). Причины записаны комментарием в самой миграции.
3. **Профиль релиза пришлось уточнить по измерению.** `opt-level = 3` для всех crate'ов
   дал WASM 1.94 МБ против 886 КБ. Решение — `opt-level = "z"` через
   `[profile.release.package.bandlog-app]`.
4. **`[build.opt]` в Trunk.toml не работает, а wasm-opt отсутствовал.** После установки
   `wasm-opt` (binaryen 134) verbose-лог trunk показал, что уровень задавался дефолтным
   **`-O`**, а не `-Oz`: секция `[build.opt]` в trunk 0.22 не читается и молча
   игнорируется. Уровень берётся из атрибута `data-wasm-opt="z"` в `index.html`.
   Исправлено: атрибут добавлен, мёртвая секция `[build.opt]` удалена из Trunk.toml.

   Замеры WASM (один и тот же код, чтобы не смешивать правки с профилем):

   | Конфигурация | Размер |
   |---|---|
   | исходный код, `opt-level z`, без wasm-opt | 886 556 |
   | мои правки, `opt-level z`, без wasm-opt | 1 000 672 |
   | мои правки, `opt-level 3` | 1 939 485 |
   | мои правки, `opt-level 3` + `wasm-opt -Oz` | 1 859 068 |
   | **итог: `opt-level z` для app + `wasm-opt -Oz`** | **973 357** |

   Вывод: размер WASM определяет уровень cargo, а не постобработка — `wasm-opt -Oz`
   экономит лишь ~2.7% на уже «z»-компилированном коде и не спасает `opt-level 3`.
   Поэтому натив получает 3, WASM остаётся «z».

### Не сделано (сознательно)

- **Вынос `movenet.onnx` из бинаря** (9.4 МБ, `include_bytes!`). Меняет упаковку
  Android (`jniLibs`/`assets`) — требует проверки на устройстве.
- **`wasm-opt` ставился в окружение, но не закоммичен** — в README добавлено как
  требование сборки, в CI его нужно ставить явно (`trunk` сам скачает его, если
  в PATH нет бинаря, но версия тогда не контролируется).
- **Типизация IPC-ошибок и валидация draft'ов** — это C1 (корректность), не производительность.
- **`js_sys::eval` в CSP** — B3 закрыт, но сама CSP (`security.csp: null`) не включена:
  это отдельное решение из C3.
- Проверка на реальном устройстве/эмуляторе: все правки проверены компилятором, тестами
  и `EXPLAIN QUERY PLAN`, но не прогоном камеры на телефоне.
