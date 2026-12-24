# BandLog — план улучшений

Дата: 2026-06-12. Источник: анализ проекта (clippy/fmt чистые, 127 тестов,
см. также `plans/perf-review.md` — perf-блок B там уже закрыт).

**Статус (2026-06-12):** C19, C20, A1–A10 выполнены и зачёркнуты. Второй заход
по C19: отложенные пункты закрыты (`CalibSession`, `DiagLog`, подкомпоненты
`TrainerView`); 154 теста, clippy 0, fmt чисто. Android-сборка пересобрана
и подписана — на проверке устройства. Остались: раздел B (отложено) и D
(roadmap фич).

## Правила работы

- ~~Не коммитить и не мержить до проверки на приложении~~ — проверка
  пройдена, коммит разрешён (2026-06-12). Мерж — отдельным решением.
- **CI/CD не нужен** — приложение Android/десктопное, сборка и проверка руками
  (`build-android.sh`, `cargo tauri dev`). Пункт про CI из анализа отклонён.
- Порядок: сначала **C** (рефакторинг больших компонентов), затем **A**
  (корректность).

---

## C. Структура и тестируемость

### C19. Гигантские файлы

- [x] ~~`crates/core/src/rep_counter.rs` — 2083 строки → каталог `rep_counter/`
      из 9 модулей (`types`, `angle`, `gate`, `detector`, `calibration`,
      `cycle`, `side`, `guards` + `mod.rs` с re-export). Публичный API
      сохранён, все 58 тестов перенесены вместе с кодом.~~
- [x] ~~`crates/app/src/views/trainer/detection.rs` — 1353 → `detection/mod.rs`
      (цикл) + `detection/support.rs` (чистые хелперы, константы, тесты).~~
- [x] ~~`crates/app/src/views/trainer/mod.rs` — 1053 → 1022: `share_log` вынесен
      в `share.rs` (независим от Leptos), `webview_info` → чистая функция
      `webview_version_from` с тестами.~~
- [x] ~~**Осознанно отложено (до проверки на устройстве):** сам цикл детекции
      (~1100 строк, ~40 мутабельных переменных) и god-component `TrainerView`.~~
      **Закрыто вторым заходом:** состояние калибровки (диапазон, ограниченный
      буфер образцов, доли качества, выбор стороны) → `CalibSession`, буфер и
      тайминги diag-лога → `DiagLog` (оба в `detection/support.rs`, тесты);
      разметка `TrainerView` → `CalibrationPanel` и `CameraPanel`
      (`trainer/components/`, markup ~330 → ~90 строк). Логика цикла не
      менялась — только перенос состояния в structs; APK пересобран.

### C20. Тесты

- [x] ~~`bandlog-pose` — было 0 тестов → 6: `letterbox_into` (square/landscape/
      portrait + dtype i32/f32) и `decode` (центр/грани tensor → кадр).~~
- [x] ~~`src-tauri` — было 0 тестов → 4: логика NNAPI crash-guard извлечена в
      `src-tauri/src/nnapi.rs` (таблица решений `decide/arm/survive/clear`)
      и покрыта тестами на temp-каталоге.~~
- [ ] IPC-тесты команд через `tauri::test::mock_app` отложены: `generate_context!`
      требует собранного frontend dist (ломает `cargo test` на чистой копии),
      а команды — тонкие обёртки над repo-слоем, уже покрытым в bandlog-db.

---

## A. Корректность

### ~~A1. Light недостижим из RIR~~ — исправлено: кнопка «3+» пишет rir=4

~~UI даёт RIR `0,1,2,3`, где «3+» — это `rir=3` (`components/set_fields.rs`),
а `core/src/domain/intensity.rs`: `rir <= 3.0 → Moderate`. Лёгкие подходы
навсегда помечаются средними → `load_score` завышен.
Исправить: либо «3+» пишет 4, либо граница `rir < 3.0 → Moderate`.
Тест `from_rir(3.0) == Moderate` обновить осознанно.~~

### ~~A2. Потеря повторений в «Тренере»~~ — исправлено: команда `save_all_sets` (одна транзакция), драфты очищаются только при успехе

~~`views/trainer/review.rs`: цикл `add_set` по одному подходу; если все N упали,
`clear_set_drafts` всё равно вызывается (`let _ = ...`) → драфты удалены,
в тренировку ничего не записано. Плюс N IPC-раунд-трипов.
Исправить: команда `save_all_sets` (одна транзакция), `clear_set_drafts`
вызывать только при успехе.~~

### ~~A3. IPC-ошибки молча глотаются~~ — исправлено: баннеры ошибок в today/history/inventory, откат тумблеров при Unsaved в trainer; trainer_log/clear drafts — best-effort с комментарием

~~`let _ = ipc::call(...)` в `today.rs`, `history.rs`, `inventory.rs`,
`trainer/mod.rs`, `trainer/review.rs`, `trainer/detection.rs`.
Для `trainer_log` — приемлемо; для `delete_set` / `discard_workout` /
`finish_workout` / `archive_band` — нет: UI показывает «успех», запись не удалена.
Исправить: показывать ошибку, откатывать оптимистичный UI.~~

### ~~A4. `IpcError` написан и не используется~~ — исправлено: команды возвращают типизированный `IpcError`, фронт десериализует его

~~`core/src/error.rs` — сериализуемый enum; команды возвращают `Result<T, String>`.
Фронт не отличает «не найдено» от «невалидные данные».
Исправить: типизированная ошибка через IPC (см. A3).~~

### ~~A5. Доменной валидации нет~~ — исправлено: `validate()` у BandDraft/ExerciseDraft/CalibrationArgs в core, вызов на границе repo, тесты

~~`save_band` примет `min_kg=20, max_kg=5` (натяжение «падает» при растяжении);
пустое `name` проходит; `stretch_pct` не зажимается в 0..=120.
Исправить: валидация в `core` на границе draft → repo.~~

### ~~A6. Битый JSON тихо превращается в «резинки не было»~~ — исправлено: повреждение логируется в stderr (`parse_bands_json` + match-ветки); деградация сохранена

~~`unwrap_or_default()` в `bands.rs:21`, `analytics.rs:107`, `drafts.rs:14`:
тоннаж и пиковая нагрузка занижаются без признака ошибки.
Исправить: логировать/сигнализировать повреждённые данные.~~

### ~~A7. Дашборд смешивает завершённые и незавершённые тренировки~~ — исправлено: единый фильтр `finished_at IS NOT NULL` во всех запросах дашборда, тест переписан

~~`workouts_count`, `sets_count`, `total_volume_kg`, `avg_rir` — без
`finished_at IS NOT NULL`; `weekly` — только по завершённым.
Цифры карточки не сходятся с суммой баров.
Исправить: единый фильтр (или осознанно задокументировать разницу).~~

### ~~A8. Мутирующие операции по несуществующему id~~ — исправлено: `delete_set`, `set_workout_intensity`, `archive_band`, `archive_exercise` проверяют число затронутых строк, тесты

~~`set_workout_intensity` → UPDATE 0 строк → `workout_detail` падает с сырым
`sqlite: query returned no rows`; `archive_band`, `delete_set`,
`archive_exercise` — «успех» при 0 затронутых строк.
Исправить: проверка существования (паттерн `discard_workout`).~~

### ~~A9. Формула e1RM в двух местах~~ — исправлено: SQL собирает сырые пары, максимум по упражнению считает `stats::e1rm` — единственный источник истины

~~`core/src/stats.rs::e1rm()` не вызывается нигде; реальная формула —
хардкодом в SQL (`analytics.rs:44`). Исправить: unify (убрать дубль).~~

### ~~A10. История упирается в 100 записей~~ — исправлено: пагинация «Загрузить ещё», offset в list_workouts, тест

~~`history.rs`: `limit: Some(100)`, offset не используется, «загрузить ещё» нет.
Исправить: пагинация.~~

---

## B. Мелочи (отложено, не блокер)

- [ ] ONNX-модели (16 МБ) в git обычными blob'ами — Git LFS или download на
      этапе сборки.
- [x] ~~`plan.md` испорчен: первые ~90 строк — вставленный чат-лог. Почистить.~~ — очищен 2026-06-12: метаданные чата и тривиальный Q&A убраны, кодовые блоки обёрнуты в fences, обсуждение оформлено разделами.
- [x] ~~Нет `rust-toolchain.toml` (edition 2024) — запинить toolchain.~~ — запинен 2026-06-12: channel 1.100.0 + цели wasm/android (`rust-toolchain.toml`).
- [ ] Нет лицензии.
- [ ] `ort = "2.0.0-rc.15"` — release candidate в проде; следить за релизом.
- [x] ~~web-sys: неиспользуемые фичи~~ — убраны 2026-06-12: `HtmlSelectElement`, `Location`, `Storage`; оказалось, что `Clipboard` (share.rs) и `Performance` (camera.rs) используются — оставлены.
- [ ] Таблица `measurement` — 0 использований.
- [ ] `csp: null` + `withGlobalTauri: true` — для личного приложения терпимо,
      но можно ужесточить.

## D. Фичи (roadmap из README)

Чарты прогресса, экспорт/бэкап JSON+CSV, шаблоны тренировок,
калибратор-мастер, настройки единиц, recovery-подсказки, mobile-polish.