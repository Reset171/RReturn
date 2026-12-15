# Перехватчики (`TimelineInterceptor`) и состояние модов (`StateProvider`)

Руководство по реактивному перехвату событий RReturn и нативной сериализации собственного состояния мода в снимках, на диске и при скраббинге ([src/api/hooks.rs](../../src/api/hooks.rs), [src/runtime/api/api_bridge.rs](../../src/runtime/api/api_bridge.rs), [src/runtime/api/api_custom_state.rs](../../src/runtime/api/api_custom_state.rs)).

---

## 1. Перехватчики жизненного цикла (`TimelineInterceptor`)

Трейт `TimelineInterceptor: Send + Sync` позволяет:
- инспектировать параметры сохранения, отката, смерти и скраба;
- **наложить вето** (`Decision::Cancel(reason)` / `DeathDecision::CancelRollback(reason)`);
- **динамически подменить** слот/измерение, политику отката или временные правила только для конкретной операции (`PreSaveContext`, `PreRollbackContext`, `DeathInterceptContext`);
- реагировать на завершение операций (`after_save`, `after_rollback`, `after_scrub_commit`, `on_scrub_seek`, `on_scrub_cancel`, `on_slot_deleted`).

Регистрация и удаление:
- `register_interceptor(Arc<dyn TimelineInterceptor>) -> String` *(повторная регистрация с тем же `id()` заменяет старый перехватчик; список сортируется по убыванию `priority()`, затем по `seq`)*
- `unregister_interceptor(id: &str) -> bool`

### Полный жизненный цикл методов

| Метод | Когда вызывается | Что можно менять / возвращать |
|---|---|---|
| `before_save(&self, ctx: &mut PreSaveContext) -> Decision` | Перед захватом чекпоинта/коммита | Можно менять `ctx.queue_disk`, `ctx.silent_chat`. `Decision::Cancel(reason)` отменяет сохранение (при отмене вызовется `after_save` с `success = false`). |
| `after_save(&self, ctx: &PostSaveContext)` | После сохранения или отмены/ошибки записи | Содержит `reason`, `slot`, `game_time`, `success`, `chunks_captured`, `entities_captured`, `duration_ms`. |
| `on_death_intercepted(&self, ctx: &mut DeathInterceptContext) -> DeathDecision` | Когда смерть ключевого игрока (хоста или LAN-гостя) вот-вот запустит автооткат | `DeathDecision::Proceed`, `CancelRollback(reason)`, `RedirectSlot(slot)`. Можно заполнить `ctx.overrides = Some(RollbackOverrides { ... })`. |
| `before_rollback(&self, ctx: &mut PreRollbackContext) -> Decision` | Перед обычным откатом (чекпоинт/слот/ветка/смерть) | Можно менять `ctx.slot`, `ctx.target_dim` и `ctx.overrides`. `Decision::Cancel(reason)` отменяет откат и вызывает `after_rollback(..., success = false)`. |
| `after_rollback(&self, ctx: &PostRollbackContext)` | После отката или вето | Содержит `reason`, `slot`, `target_game_time`, `target_dim`, `is_scrub: false`, `success`, `chunks_changed`, `entities_present`, `duration_ms`. |
| `before_scrub_start(&self, ctx: &mut ScrubStartContext) -> Decision` | Перед входом в режим скраббинга (`U` / `api scrub start`) | `Decision::Cancel(reason)` запрещает вход в скраббинг. Доступны `anchor_tick`, `min_tick`, `max_tick`, `active_dim`. |
| `on_scrub_seek(&self, ctx: &ScrubSeekContext)` | При каждом обновлении кадра/курсора в режиме скраба | Только чтение: `anchor_tick`, `current_tick`, `min_tick`, `max_tick`, `playing`, `speed`. |
| `before_scrub_commit(&self, ctx: &mut PreRollbackContext) -> Decision` | Перед фиксацией скраб-кадра (`Enter` / `api scrub commit`) | Аналогично `before_rollback` (`is_scrub == true`): можно менять `ctx.overrides` или вернуть `Decision::Cancel`. *(Примечание: `slot_override` для скраб-снимка не используется, подменяется политика/правила.)* |
| `after_scrub_commit(&self, ctx: &PostRollbackContext)` | После коммита скраб-кадра или вето | Содержит итоговые метрики (`is_scrub == true`). |
| `on_scrub_cancel(&self, ctx: &ScrubCancelContext)` | При отмене скраббинга (`Esc` / `api scrub cancel`) | Доступны `anchor_tick` и `abandoned_tick`. |
| `on_slot_deleted(&self, slot: &str)` | После удаления ветки/слота (`delete_slot_on_server`) | Позволяет зачистить внешние кэши вашего мода, привязанные к имени слота. |

### Важные детали и нюансы перехватчиков

1. **Дедупликация смерти (`500 мс`):** `api_intercept_death_once` кэширует решение для `victim_uuid` на 500 мс (`DEATH_DEDUP`), чтобы повторные тики экрана смерти/состояния не вызывали `on_death_intercepted` по несколько раз подряд (после успешного отката кэш сбрасывается).
2. **Если в цепочке несколько перехватчиков:**
   - Первый же `Decision::Cancel` в `before_save` / `before_rollback` / `before_scrub_start` / `before_scrub_commit` немедленно прерывает цепочку и отменяет операцию.
   - В `on_death_intercepted` первый же `DeathDecision::CancelRollback` прерывает цепочку и отменяет автооткат. Если возвращён `RedirectSlot(name)`, проверяется `is_valid_slot_name(name.trim())`, и последний валидный `RedirectSlot` в цепочке перенаправит откат на указанный слот/ветку.
3. **Разрешение `slot` и `target_dim` в `before_rollback`:**
   - Если заполнено `ctx.overrides.slot_override`, оно имеет приоритет над изменением `ctx.slot`. Если итоговый слот отличается от исходного, RReturn автоматически разрешит коммит и при необходимости подгрузит снимок с диска (`hydrate_commit_from_disk_on_server`).
   - Если заполнено `ctx.overrides.target_dim_override`, оно имеет приоритет над изменением `ctx.target_dim`.
4. **Причины операций (`SaveReason` / `RollbackReason`):**

```rust
pub enum SaveReason {
    Hotkey,
    Command,
    SlotSave,
    Autosave,
    BossDefeat,
    Api { caller_mod: String, tag: String },
}

pub enum RollbackReason {
    DeathRollback { victim_uuid: Option<u128> },
    HotkeyLoad,
    CommandLoad,
    SlotLoad,
    ScrubCommit { target_tick: i64 },
    Api { caller_mod: String, tag: String },
}
```

### Пример перехватчика с временными правилами на конкретный откат

```rust
use rreturn::api::prelude::*;

pub struct QuestGuard;

impl TimelineInterceptor for QuestGuard {
    fn id(&self) -> &str {
        "questmod:rollback_guard"
    }

    fn priority(&self) -> i32 {
        30
    }

    fn scope(&self) -> Scope {
        Scope::CurrentWorld
    }

    fn before_save(&self, ctx: &mut PreSaveContext) -> Decision {
        // Не разрешаем автосохранение в босс-измерении, но ручной F6/API — разрешаем
        if ctx.reason == SaveReason::Autosave && ctx.active_dim == "questmod:boss_realm" {
            return Decision::Cancel("autosave blocked in boss_realm".into());
        }
        Decision::Allow
    }

    fn before_rollback(&self, ctx: &mut PreRollbackContext) -> Decision {
        // Если откат инициирован смертью, в этой одной операции дополнительно сохраним опыт
        if matches!(ctx.reason, RollbackReason::DeathRollback { .. }) {
            ctx.overrides.policy.insert("player_experience", false);
        }
        Decision::Allow
    }
}
```

---

## 2. Хранение собственного состояния мода (`StateProvider`)

Если ваш мод держит внутренние глобальные структуры, реестры, графы энергии или квесты **вне** стандартных блоков, сущностей и Horizon attachments, реализуйте `StateProvider`:

```rust
pub trait StateProvider: Send + Sync {
    fn id(&self) -> &str; // с пространством имён, например "mymod:mana_network"
    fn scope(&self) -> Scope { Scope::Process }
    fn capture(&self, ctx: &CaptureStateContext) -> Option<Vec<u8>>;
    fn restore(&self, ctx: &RestoreStateContext, payload: Option<&[u8]>);
    fn capture_scrub_tick(&self, tick: i64) -> Option<Vec<u8>> { None }
    fn preview_scrub_tick(&self, tick: i64, payload: Option<&[u8]>) {}
}
```

### Где и как хранятся байтовые данные

1. **Чекпоинты, ветки и коммиты (RAM + диск):**
   - При каждом захвате снимка (`capture_timeline_snapshot_in_memory`) RReturn вызывает `provider.capture(&ctx)`. Если вернулось `Some(bytes)`, данные кладутся в `TimelineSnapshot.custom_states: Option<Arc<BTreeMap<String, Vec<u8>>>>` под ключом `provider.id()`.
   - При записи чекпоинта на диск карта `custom_states` сериализуется в NBT-секцию `globals.custom_states` как `Tag::Compound` из `Tag::ByteArray` (см. `encode_custom_states_tag` / `decode_custom_states_tag` в `persistence.rs` и `load_disk.rs`). Это означает, что данные **переживают выгрузку снимка из RAM и перезапуск игры**.
   - Проверить размеры сохранённых блоков данных по провайдерам можно командой `/rreturn api inspect custom_states [slot]`.
2. **При откате (`restore`):**
   - RReturn всегда вызывает `provider.restore(&ctx, payload)` для каждого зарегистрированного провайдера.
   - Если снимок был создан до появления провайдера или `capture` тогда вернул `None`, `payload` будет **`None`** — обязательно обрабатывайте `None` как чистый сброс/значение по умолчанию!
3. **Интерактивный скраббинг (`capture_scrub_tick` / `preview_scrub_tick`):**
   - Во время активной записи скраб-таймлайна на серверном тике вызывается `provider.capture_scrub_tick(game_time)`. Кадры складываются в кольцевой буфер `SCRUB_CUSTOM_FRAMES` (до `24 000` тиков в RAM; при поиске кадра `tick` берётся точный тик либо последний записанный `<= tick`).
   - При перемотке на клиенте `scrub_playback` вызывает `provider.preview_scrub_tick(applied_tick, payload)`.
   - При коммите скраб-кадра (`ScrubServerReplay`) в собранный снимок автоматически подставляется `custom_states = api_get_scrub_custom_frame(rec.game_time)` и вызывается `restore(&ctx, payload)`.
   - **Важное ограничение:** буфер `SCRUB_CUSTOM_FRAMES` хранится в оперативной памяти (до 24 000 кадров) и очищается при закрытии мира; в дисковые сегменты скраба (`scrub_timeline/*.zseg`) он не записывается, в отличие от чекпоинтов/коммитов (`globals.custom_states`).
