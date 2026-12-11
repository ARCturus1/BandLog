# План: прототип «Тренер по камере» для BandLog (вариант A — MediaPipe WASM + Rust-обёртка)

## Цель
Проверить главные технические риски и показать рабочий пайплайн на устройстве:
**камера WebView → MediaPipe Pose (WASM/WebGL) → скелет поверх видео → счётчик повторений (Rust)**.

Вся бизнес-логика — на Rust (Leptos frontend + bandlog-core). JS-код не пишем;
инференс выполняется в оптимизированном MediaPipe WASM, к которому из Rust обращаемся через `js-sys`.

## Что уже проверено в репозитории
- `src-tauri/gen/android/.../RustWebChromeClient.kt` — Tauri/wry **уже** обрабатывает
  `onPermissionRequest`: `RESOURCE_VIDEO_CAPTURE` разрешается, runtime-разрешение
  CAMERA запрашивается автоматически. Нужна только декларация в манифесте.
- Frontend: `crates/app` — Leptos 0.8 CSR (wasm32, Trunk), уже есть JS-шим `__ipc__` в `index.html`.
- Бэкенд: `src-tauri` — тонкий слой команд над `bandlog-db`; в прототипе не трогаем.

## Шаги

### 1. CAMERA permission в Android-манифест
`src-tauri/gen/android/app/src/main/AndroidManifest.xml`:
```xml
<uses-permission android:name="android.permission.CAMERA" />
<uses-feature android:name="android.hardware.camera" android:required="false" />
<uses-feature android:name="android.hardware.camera.autofocus" android:required="false" />
```
(файл в `gen/` — официальный способ правки; Tauri при regenerates сохраняет изменения)

### 2. Медиа-ассеты MediaPipe в бандл (офлайн, без CDN)
Скачать через npm в `crates/app/vendor/`:
- `vision_bundle.mjs` (из `@mediapipe/tasks-vision`, последняя 0.10.x)
- `wasm/vision_wasm_internal.js` + `wasm/vision_wasm_internal.wasm` (SIMD-версии)
- `pose_landmarker_lite.task` (~5.5 МБ, Google storage — лёгкая модель, 33 точки)

Подключение в `crates/app/index.html`:
```html
<link data-trunk rel="copy-dir" href="vendor" data-target="vendor" />
```
Trunk скопирует в `dist/vendor/` без обработки — файлы грузятся с `tauri://localhost`.

### 3. web-sys features в `crates/app/Cargo.toml`
Добавить: `MediaDevices`, `MediaStream`, `MediaStreamConstraints`, `MediaTrackConstraints`,
`MediaStreamTrackingOptions`(?), `HtmlVideoElement`, `HtmlCanvasElement`,
`CanvasRenderingContext2D`, `Url`, `Navigator`, `HtmlElement`.

### 4. Rust-обёртка MediaPipe — `crates/app/src/mp.rs`
- Динамический `import("vendor/vision_bundle.mjs")` через `js_sys::eval` + `wasm_bindgen_futures::JsFuture`
  (без единого JS-файла; в Chromium dynamic import из eval работает).
- Типизированные обёртки: `FilesetResolver.forVisionTasks("vendor/wasm")`,
  `PoseLandmarker.createFromOptions(...)` (runningMode: VIDEO, numPoses: 1).
- `detect_for_video(video_el, timestamp_ms) -> Vec<Landmark>` — 33 точки (x, y, z, visibility).
- Ошибки → `Result<_, JsValue>` с понятными сообщениями (нет камеры / модель не загрузилась).

### 5. Экран «Тренер» — `crates/app/src/views/trainer.rs`
- `getUserMedia({video: {facingMode: "environment", width: 640}})` → `<video>` (playsinline, muted).
- `<canvas>` поверх видео: отрисовка скелета (соединения MediaPipe Pose Landmarks) + FPS.
- Цикл `requestAnimationFrame` → `detect_for_video` → рендер + счётчик повторений.
- Состояние: «камера выключена / идёт съёмка / ошибка» + кнопка «Начать/Стоп».
- Маршрут `/trainer` в `app.rs` + пункт «Тренер» в нижней навигации.

### 6. Счётчик повторений — `crates/core/src/rep_counter.rs`
Чистый Rust, без зависимостей от браузера (тестируется на десктопе):
- `RepDetector::new(joint_angle_fn)` — конечный автомат: ожидание → опускание
  (угол < порога) → возврат (угол > порога) = +1 повторение; таймаут 3 с в нижней
  точке = сброс.
- Прототип: детект приседаний по углу колено-бедро-плечо (или упрощённо —
  вертикальная дистанция hip→ankle, если landmark-углы шумят).
- Юнит-тесты: синтетическая траектория угла → ожидаемое число повторений.
- Подключение в `trainer.rs` через `bandlog-core` (уже в зависимостях).

### 7. Сборка и проверка
- `cargo check --workspace` (нативная часть не должна сломаться).
- `cd crates/app && trunk build --release` — wasm собирается без ошибок.
- APK: `cargo tauri android build` (требует Android SDK/NDK — соберём, если окружение позволяет;
  иначе инструкция).
- Тест на устройстве: камера включается, скелет рисуется, FPS виден, счётчик растёт.

## Ожидаемый результат прототипа
Рабочий экран на телефоне: камера + скелет в реальном времени + счётчик приседаний.
После этого — следующие итерации: выбор упражнения, запись сессии в БД (`start_workout`/`add_set`),
калибровка углов под пользователя.

## Риски и меры
| Риск | Мера |
|---|---|
| `getUserMedia` не работает в WebView Tauri | Код ChromeClient уже есть (шаг 1); если нет — отладка по логам logcat |
| Dynamic import из `eval` заблокирован CSP | В `tauri.conf.json` `csp: null` — не заблокирован |
| Производительность WASM на слабом телефоне | Модель lite (5.5 МБ), 640×480, numPoses=1; при нужде — вариант B (нативный ort) |
| Шум углов → ложные повторения | Пороги + гистерезис в `RepDetector`, юнит-тесты |