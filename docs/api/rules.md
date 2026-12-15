# Правила фильтрации и слияния (`RuleBuilder` / `RuleSpec`)

Правила позволяют декларативно или через Rust-коллбэки задавать, какие области мира, блок-сущности, мобы, слоты игроков, Horizon attachments и глобальные таблицы должны откатиться, остаться живыми или объединиться по маске полей.

См. исходники: [src/api/rules.rs](../../src/api/rules.rs), [src/api/registry.rs](../../src/api/registry.rs), [src/runtime/api/api_eval.rs](../../src/runtime/api/api_eval.rs) и модули `api_selective_*.rs`.

---

## 1. Регистрация, приоритеты и управление правилами

```rust
use rreturn::api::prelude::*;

let spec = RuleBuilder::new("mymod", "safe_zone") // id станет "mymod:safe_zone"
    .priority(20)
    .enabled(true)
    .mode(TimelineMode::Both)
    .scope(Scope::CurrentWorld)
    .policy("world_weather", false)
    .preserve_blocks_in_box(Some("minecraft:overworld".into()), [0, 60, 0], [15, 90, 15])
    .build();

let handle: RuleHandle = register_rule(spec);

// Временное отключение / повторное включение / удаление:
handle.set_enabled(false);
handle.set_enabled(true);
handle.unregister();
```

### Поведение `RuleBuilder::new(mod_id, rule_name)`
- Если `rule_name` уже содержит `':'` (например `"mymod:arena"`), оно используется как `spec.id` целиком; иначе собирается `"<mod_id>:<rule_name>"`.
- Повторный вызов `register_rule` с тем же `spec.id` **заменяет** существующее правило.
- Функции реестра:
  - `set_rule_enabled(id, enabled) -> bool`
  - `unregister_rule(id) -> bool`
  - `unregister_mod_rules(mod_id) -> usize` (удаляет все правила с `spec.mod_id == mod_id`)
  - `clear_rules()`
  - `list_rules() -> Vec<RuleSummary>`

### Разрешение конфликтов между правилами
- Активные правила с подходящим `TimelineMode` сортируются по убыванию `priority` (при равенстве — по возрастанию порядкового номера регистрации).
- Карты `PolicyOverrideMap` применяются от низшего приоритета к высшему; разовый `RollbackOverrides.policy` побеждает все правила.
- Для списков `blocks`, `block_entities`, `entities`, `attachments`, `globals` перебор идёт сверху вниз и завершается на **первом** правиле, вернувшем действие/резолюцию, отличную от `Default`.

---

## 2. Выборочный откат блоков (`BlockRule`)

```rust
pub struct BlockRule {
    pub region: RegionSelector,
    pub live_block: IdMatcher,      // матчит ID живого блока до отката (например "minecraft:lapis_block")
    pub snapshot_block: IdMatcher,  // матчит ID блока в снимке (например "minecraft:air")
    pub action: BlockAction,
    pub affect_block_entities: Option<bool>,
    pub affect_ticks: Option<bool>,
}
```

### Варианты `BlockAction`
- `BlockAction::Default` — передать управление следующему правилу (иначе действует политика `blocks`).
- `BlockAction::RestoreSnapshot` — вернуть блок из снимка и заблокировать менее приоритетные `PreserveLive`-правила в этой точке (работает поверх этапа восстановления чанков при `blocks = true`; при `blocks = false` чанки остаются живыми и `RestoreSnapshot` не перезаписывает их снимком).
- `BlockAction::PreserveLive` — сохранить живой блок (не откатывать эту позицию).
- `BlockAction::SetBlockId(String)` — выставить состояние по умолчанию для указанного ID блока (например `"minecraft:emerald_block"`).
- `BlockAction::Callback(BlockEvalCallback)` — динамическое решение на каждую клетку:

```rust
pub struct BlockEvalCtx<'a> {
    pub dim: &'a str,
    pub pos: [i32; 3],
    pub live_block_id: &'a str,
    pub snapshot_block_id: &'a str,
    pub is_scrub: bool,
}

pub enum BlockResolution {
    Default,
    RestoreSnapshot,
    PreserveLive,
    SetBlockId(String),
}
```

### Флаги `affect_block_entities` и `affect_ticks`
- `affect_block_entities: Some(false)` сохраняет живую блок-сущность в этой позиции, даже если глобальная политика `block_entities = true` (если позиция не перекрыта более приоритетным `BlockEntityRule`!). `Some(true)` — принудительно откатывает блок-сущность из снимка. Удобные шорткаты `RuleBuilder::preserve_blocks_in_box(...)` и `RuleBuilder::preserve_block_type(...)` сразу выставляют оба флага в `Some(false)`.
- `affect_ticks: Some(false)` сохраняет живые запланированные тики блоков и жидкостей (`OrderedTicks`) для совпадающих координат вместо тиков из снимка.

> **Совет по производительности:** при наличии только `PreserveLive` / `RestoreSnapshot` RReturn пропускает секции чанков без изменений (`Arc::ptr_eq` и сравнение палитр секций). Если в активном плане есть хотя бы один `SetBlockId` или `Callback`, сканер обязан проверить каждую клетку в чанках, пересекающих `region.may_intersect_chunk(...)`. Сужайте `region` до конкретных чанков/коробки!

---

## 3. Выборочный откат блок-сущностей (`BlockEntityRule`)

```rust
pub struct BlockEntityRule {
    pub region: RegionSelector,
    pub block_id: IdMatcher, // ID блока в восстановленном мире на этой позиции
    pub action: BlockEntityAction,
}
```

### Режимы `BlockEntityAction`

| Вариант | Поведение для совпавшей блок-сущности |
|---|---|
| `Default` | Следует `BlockRule.affect_block_entities` или глобальной политике `block_entities` |
| `RestoreSnapshot` | Полностью взять блок-сущность из снимка |
| `PreserveLive` | Полностью сохранить живую блок-сущность |
| `KeepNbtKeys(Vec<String>)` | Взять блок-сущность из снимка, затем скопировать перечисленные ключи/пути (`"cooking_total_time"`, `"ForgeData.energy"`) из живой (если в живой ключа нет — удалить его и в результате) |
| `RestoreOnlyNbtKeys(Vec<String>)` | Оставить живую блок-сущность, перезаписав только указанные ключи/пути из снимка |
| `KeepItems` | Сокращение для `KeepNbtKeys(["Items"])`: вернуть остальное состояние из снимка, но оставить живое содержимое контейнера |
| `RestoreItemsKeepOther` | Сокращение для `RestoreOnlyNbtKeys(["Items"])`: оставить живое состояние (прогресс плавки, кастомные поля), но откатить `Items` |
| `Callback(BlockEntityCallback)` | Вызывает `Fn(&BlockEntityEvalCtx<'_>) -> BlockEntityResolution` (`Default`, `RestoreSnapshot`, `PreserveLive`, `ReplaceNbt(ApiTag)`) |

---

## 4. Выборочный откат сущностей (`EntityRule`)

```rust
pub struct EntityRule {
    pub selector: EntitySelector,
    pub action: EntityAction,
}
```

### Стратегии `EntityAction`

| Стратегия | Что делает с живой и снимочной сущностью (по `entity_id`) |
|---|---|
| `Default` | Следует `entities_presence` (и `dropped_items` / `experience_orbs`) |
| `RestoreFull` | Принудительный полный откат из снимка |
| `PreserveLive` | Полный иммунитет: живые остаются как есть, появившиеся после чекпоинта не удаляются, убитые не возрождаются |
| `SkipDespawn` | Сущности из снимка откатываются, но **новые** (созданные после чекпоинта) не удаляются |
| `RestoreMissingOnly` | Живые остаются нетронутыми (`Mob` проверяется как `alive() && death_time == 0`), а исчезнувшие/убитые со времени чекпоинта возрождаются из снимка |
| `RemoveBoth` | Удалить подходящую сущность и из живого, и из откаченного мира |
| `Partial(EntityFieldMask)` | Если сущность есть и в живом мире, и в снимке — точечное слияние полей по маске |
| `Callback(EntityEvalCallback)` | Индивидуальное решение `EntityResolution` (`Default`, `RestoreSnapshot`, `PreserveLive`, `Remove`, `ApplyPatch(EntityPatch)`) |

### `EntityFieldMask` (для `Partial`)

```rust
pub struct EntityFieldMask {
    pub presence: bool,          // возрождать/сохранять при наличии только в одном таймлайне
    pub position: bool,          // координаты (для мобов на чекпоинте выставляет sync_position)
    pub velocity: bool,          // вектор скорости
    pub rotation: bool,          // повороты (yaw/pitch, у мобов ещё body_yaw/head_yaw/head_pitch)
    pub health: bool,            // health (у мобов также hurt_time и death_time)
    pub ai_and_brain: bool,      // (только Mob) ai и no_ai
    pub nbt_and_equipment: bool, // (Mob: extra, custom_name, persistent; DroppedItem: stack; ItemFrame: item+rotation; ArmorStand: equipment+pose)
}
```

### Отличия `Mob` от не-мобовых сущностей в `Callback` и `ApplyPatch`
- **Для `EntityFamily::Mob`:** в `EntityEvalCtx` передаются полные `live_nbt: Some(ApiTag)` и `snapshot_nbt: Some(ApiTag)`. Возвращённый `EntityResolution::ApplyPatch(patch)` при заполненном `patch.replace_nbt` пересобирает моба целиком через `mob_from_nbt_with_random` и сверху применяет `position`/`velocity`/`health`.
- **Для остальных семейств (`api_selective_entities_world.rs`):** в `EntityEvalCtx` поля `live_nbt` и `snapshot_nbt` равны `None`. `ApplyPatch` работает по базовой структуре (приоритетно снимок или живая) и обновляет `position`, `velocity`, `health` там, где они есть у типа сущности. Для `Painting`, `ItemFrame`, `Rocket`, `Dragon` патчи позиции/скорости игнорируются (их проще контролировать через `PreserveLive`/`RestoreSnapshot`/`Remove`).

---

## 5. Выборочный откат игроков (`PlayerRule`)

Применяется ко всем онлайн-игрокам (и к локальному хосту, и к LAN-гостям). Локальному клиенту состояние немедленно зеркалируется, а гостям/хосту рассылаются пакеты синхронизации с сервера.

```rust
pub struct PlayerRule {
    pub selector: PlayerSelector,
    pub fields: PolicyOverrideMap,      // произвольные булевы переопределения полей политики
    pub dimension: Option<bool>,
    pub position: Option<bool>,
    pub motion: Option<bool>,
    pub health: PlayerFieldAction,
    pub hunger: PlayerFieldAction,
    pub experience: PlayerFieldAction,
    pub inventory: InventoryRestoreMode,
    pub ender_chest: InventoryRestoreMode,
    pub effects: EffectsRestoreMode,
    pub cooldowns: Option<bool>,
    pub abilities: Option<bool>,
    pub recipe_book: Option<bool>,
    pub spawn_point: Option<bool>,
    pub advancements: Option<bool>,
    pub stats: Option<bool>,
    pub custom: Option<PlayerEvalCallback>,
}
```

### Режимы скалярных полей (`PlayerFieldAction`: для `health`, `hunger`, `experience`)
- `Default` — использовать итоговую политику игрока (`true`/`false`).
- `Overwrite` — взять значение из снимка *(Примечание: при восстановлении здоровья игрока в `restore_players.rs` и `restore_remote_guests.rs` всегда применяется защита `.max(1.0)`, чтобы игрок не возродился с `0 HP`)*.
- `PreserveLive` — оставить текущее живое значение.
- `PreserveOnDeath` — оставить живое только если это откат после смерти (`is_death_rollback`), иначе откатить.
- `KeepHigher` — `live.max(snap)`.
- `KeepLower` — `live.min(snap)`.

### Режимы инвентаря и эндер-сундука (`InventoryRestoreMode`)
- `Default` / `Overwrite` / `PreserveLive`.
- `KeepMatchingItems(IdMatcher)` — откатить инвентарь (и броню/вторую руку, если не эндер-сундук), но **сохранить** живые предметы, чей ID подходит под матчер (например, соулбаунд-артефакт `"mymod:soul_*"`).
- `KeepSlots(Vec<usize>)` — сохранить живые слоты с индексами `0..36` (остальное откатить).
- `RestoreOnlySlots(Vec<usize>)` — сохранить весь живой инвентарь (включая броню и вторую руку!), перезаписав из снимка **только** указанные слоты `0..36`.
- `KeepHotbar` — сохранить живой хотбар (слоты `0..9`, не действует на эндер-сундук), всё остальное откатить из снимка.
- `KeepArmorAndOffhand` — сохранить живую броню (`[4]`) и вторую руку (`offhand`), откатив основную сетку слотов `0..36`.
- `Callback(InventoryEvalCallback)` — вызывается для каждого индекса слота (`0..len`) с `InventoryEvalCtx { player_uuid, slot, is_ender_chest, live_item, snapshot_item, is_scrub }` и возвращает `InventorySlotResolution::{Default, UseSnapshot, KeepLive, Clear}`. *(Примечание: послотовый `Callback` вызывается для слотов `inventory`/`ender_items`; для брони/второй руки при `Callback` действует `default_restore` политики `player_inventory`.)*

### Режимы эффектов зелий (`EffectsRestoreMode`)
- `Default` / `Overwrite` / `PreserveLive`.
- `KeepMatching(IdMatcher)` — взять эффекты из снимка (исключив совпадающие с матчером) + добавить подходящие живые эффекты.
- `ExcludeMatching(IdMatcher)` — взять эффекты из снимка, полностью отфильтровав совпадающие с матчером (например, снять проклятие, бывшее в чекпоинте).

### Динамический коллбэк игрока (`PlayerRule.custom`)
Позволяет на лету решить судьбу отката конкретного игрока через `PlayerEvalCtx` и вернуть `PlayerResolution`:

```rust
pub struct PlayerResolution {
    pub restore_position: Option<bool>,
    pub restore_dimension: Option<bool>, // учитывается сервером для игроков/гостей при расчёте перемещения
    pub restore_motion: Option<bool>,
    pub override_pos: Option<[f64; 3]>,  // принудительно телепортировать после отката
    pub override_health: Option<f32>,    // принудительно выставить HP (.max(1.0))
    pub restore_inventory: Option<bool>,
    pub restore_ender_chest: Option<bool>,
    pub restore_effects: Option<bool>,
    pub restore_experience: Option<bool>,
}
```

---

## 6. Horizon Attachments (`AttachmentRule`)

Позволяет точечно сохранять, сбрасывать, очищать или модифицировать NBT-привязки сторонних модов по кортежу `(holder_kind, dim, namespace, name, block_pos/chunk/entity_uuid)`:

```rust
let rule = RuleBuilder::new("mymod", "merge_mana_att")
    .attachment_rule(AttachmentRule {
        selector: AttachmentSelector {
            holder_kind: AttachmentHolderKind::Player,
            dim: DimSelector::Any,
            namespace: IdMatcher::Exact("mymod".into()),
            name: IdMatcher::Exact("mana".into()),
            ..Default::default()
        },
        action: AttachmentAction::Callback(Arc::new(|ctx| {
            let live_v = ctx.live_tag.and_then(|t| t.get("val")).and_then(ApiTag::as_i32).unwrap_or(0);
            let snap_v = ctx.snapshot_tag.and_then(|t| t.get("val")).and_then(ApiTag::as_i32).unwrap_or(0);
            AttachmentResolution::Replace(ApiTag::compound([("val", ApiTag::Int(live_v.max(snap_v)))]))
        })),
    })
    .build();
```

---

## 7. Глобальные данные мира и сервера (`GlobalRule`)

| `GlobalTarget` | JSON `kind` | Что делает `GlobalAction` |
|---|---|---|
| `GameRule(IdMatcher)` | `"gamerule"`, `"game_rule"` | `PreserveLive` / `RestoreSnapshot` по каждому правилу (матчится и полное `"minecraft:..."`, и короткое имя; `Remove` не применяется) |
| `ScoreboardObjective(IdMatcher)` | `"scoreboard"`, `"scoreboard_objective"`, `"objective"` | Выборочно переносит и саму `Objective`, и все записи `PlayerScores` для неё; `Remove` удаляет задачу и её очки |
| `CommandStorage(IdMatcher)` | `"command_storage"`, `"storage"` | `PreserveLive` / `RestoreSnapshot` / `Remove` (очищает в пустой compound) по ID хранилища (`"ns:path"`) |
| `Stopwatch(IdMatcher)` | `"stopwatch"` | `PreserveLive` / `RestoreSnapshot` (в миллисекундах) / `Remove` по ID секундомера |
| `BossBar(IdMatcher)` | `"bossbar"` | `PreserveLive` / `RestoreSnapshot` / `Remove` по ID боссбара и обновляет `ui.registries.bossbars` |
| `ScheduledFunction(IdMatcher)` | `"scheduled_function"`, `"schedule"` | `PreserveLive` / `RestoreSnapshot` / `Remove` по ID отложенной функции |
