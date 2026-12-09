# Группировка подходов по упражнениям + предзаполнение нового подхода

## Цель

1. Во время тренировки (Today) и в результатах (History → раскрытие тренировки) подходы
   сортируются **по упражнениям**; внутри группы упражнения — подходы **в порядке
   заполнения** (момент добавления).
2. При добавлении нового подхода того же упражнения предзаполняются **вес, RIR и резинки**
   (список резинок + растяжение) с предыдущего подхода.

## Контекст (что уже есть)

- Бэкенд (`crates/db/src/util.rs::sets_for_workout`) отдаёт подходы `ORDER BY idx, rowid`;
  `idx` — номер подхода **внутри упражнения** (MAX(idx)+1 по exercise_id), значит внутри
  одной exercise сортировка по (idx, rowid) уже равна порядку заполнения.
  **Бэкенд не трогаем.**
- `crates/app/src/views/today.rs` — сейчас группирует только *подряд идущие* подходы с
  одинаковым именем (`out.last_mut()`): при чередовании упражнений (A, B, A) получаются
  две группы «A».
- `crates/app/src/views/history.rs` — детали тренировки показывают плоский список подходов,
  имя упражнения повторяется в каждой строке.
- `crates/app/src/components/set_editor.rs` — предзаполняет **только вес**
  (`last_weight`); резинки намеренно не наследуются (старый комментарий), RIR всегда 2.

## Изменения

### 1. `crates/app/src/views/today.rs` — группировка по exercise_id

Заменить группировку `out.last_mut()` по имени на группировку по `exercise_id`
(группа создаётся при первом появлении упражнения → порядок групп = порядок первого
включения упражнения; подходы внутри остаются в порядке idx/rowid = порядок заполнения):

```rust
let groups = Memo::new(move |_| {
    let mut out: Vec<(String, String, Vec<SetView>)> = Vec::new(); // (ex_id, name, sets)
    if let Some(w) = active.get() {
        for s in w.sets {
            match out.iter_mut().find(|(id, _, _)| *id == s.exercise_id) {
                Some((_, _, sets)) => sets.push(s),
                _ => out.push((s.exercise_id.clone(), s.exercise_name.clone(), vec![s])),
            }
        }
    }
    out.into_iter().map(|(_, name, sets)| (name, sets)).collect()
});
```

Шаблон (`<For each=groups ...>` с ключом `"{name}:{len}"`) — без изменений.

### 2. `crates/app/src/views/history.rs` — группировка в деталях тренировки

Плоский `<For>` по `d.sets` заменить на группировку по `exercise_id` (тот же паттерн):
заголовок упражнения (`<h4>`) + список подходов в порядке заполнения. Из строки
подхода убирается дублирующееся имя упражнения (оно теперь в заголовке), остальное
(pовт, вес, резинка, RIR, пиковая нагрузка, удаление) — как было.

В CSS (`crates/app/src/style.css`) добавить минимальный стиль заголовка группы:

```css
.detail-ex h4 { margin: 10px 0 2px; font-size: 14px; }
```

### 3. `crates/app/src/components/set_editor.rs` — предзаполнение вес/RIR/резинки

Состояние инициализируется данными `last_set` (предыдущий подход выбранного упражнения —
`last_set` в today.rs уже фильтруется по `exercise_id`):

```rust
let last_weight = last_set.as_ref().and_then(|s| s.weight_kg);
let last_rir    = last_set.as_ref().and_then(|s| s.rir);
let last_band_ids: Vec<String> = last_set.as_ref()
    .map(|s| s.bands.iter().map(|b| b.band_id.clone()).collect())
    .unwrap_or_default();
let last_stretch = last_set.as_ref()
    .and_then(|s| s.bands.first().map(|b| b.stretch_pct))
    .unwrap_or(60.0);

let (rir, set_rir)      = signal(last_rir.unwrap_or(2));
let (use_band, ...)     = signal(!last_band_ids.is_empty());
let (stretch, ...)      = signal(last_stretch);
let (picked, ...)       = signal(last_band_ids);
// weight — как раньше: last_weight.unwrap_or(0.0)
```

Повторы (reps) не наследуем (по-прежнему старт с 10) — в задаче не запрашивалось.
Комментарий в doc-проперсе `last_set` обновить: «вес, RIR и резинки наследуются».

## Проверка

- `cargo check --workspace` (или `cargo test -p bandlog-db` для уверенности, что бэкенд
  не задет).
- UI-сценарий: A1, B1, A2 → Today показывает 2 карточки (A: 2 подхода, B: 1), порядок
  подходов внутри — по добавлению; History detail — так же; при открытии редактора для A
  предзаполнены вес/RIR/резинки с A2.