# Программное управление, статусы и CLI `/rreturn api`

Справочник очереди действий в [src/api/registry.rs](../../src/api/registry.rs), [src/runtime/api/api_actions.rs](../../src/runtime/api/api_actions.rs), а также синтаксиса консольных команд и JSON-схем из [src/runtime/api/api_commands.rs](../../src/runtime/api/api_commands.rs) и [src/runtime/api/api_commands_json.rs](../../src/runtime/api/api_commands_json.rs).

---

## 1. Программное управление из Rust-модов

### Получение статуса и предпросмотр плана

```rust
use rreturn::api::prelude::*;

let status: RuntimeStatusSnapshot = runtime_status();
if status.world_active && status.has_checkpoint {
    let preview: PlanPreview = preview_plan("HEAD", false, None);
    println!("Активных правил: {:?}, политик: {:?}", preview.active_rules, preview.policy_overrides);
}
```

#### Поля `RuntimeStatusSnapshot`
- Мир и время: `world_active`, `game_time`, `day_time`, `active_dim`.
- VCS / слоты: `current_slot`, `head_state` (`"branch"`, `"detached"`, `"none"`), `current_branch`, `head_commit`, `has_checkpoint`, `has_autosave`, `memory_slots`.
- Скраббинг: `scrub_enabled`, `is_scrubbing`, `scrub_range: Option<(i64, i64)>`, `scrub_cursor: Option<f64>`.
- Активность API: `active_rule_count`, `state_provider_count`, `interceptor_count`, `last_rollback_ms`, `last_save_ms`.

### Очередь серверных действий

Все функции возвращают уникальный `u64` (`request_id`) и принимают `on_done: Option<ActionCompletion>`, где `ActionCompletion = Box<dyn FnOnce(ActionOutcome) + Send>`. Коллбэк срабатывает после исполнения на следующем тике.

```rust
pub struct ActionOutcome {
    pub request_id: u64,
    pub ok: bool,
    pub message: String,
    pub target_tick: Option<i64>,
}
```

#### Сохранение, откат и слоты

```rust
// 1. Сохранение в слот/ветку
let mut save_opts = SaveRequestOptions::new("mymod");
save_opts.tag = "before_raid".into();
save_opts.queue_disk = true;
save_opts.silent_chat = true;
request_save("raid_backup", save_opts, Some(Box::new(|res| {
    println!("Save ok={}: {}", res.ok, res.message);
})));

// 2. Одноразовый откат с переопределением политик и правил
let mut rb_opts = RollbackRequestOptions::new("mymod");
rb_opts.tag = "partial_rewind".into();
rb_opts.select_slot = false; // false — откатиться без переключения HEAD; true — переключиться на ветку/ревизию
rb_opts.overrides.silent_chat = true;
rb_opts.overrides.policy.insert("world_time", false);

request_rollback("raid_backup", rb_opts, None);

// 3. Копирование и удаление веток/слотов
request_slot_copy("main", "experiment", None);
request_slot_delete("experiment", None);
```

> **Примечание о `slot` в `request_save` / `request_rollback`:**
> В `request_save` имя `""` или `"default"` сохраняет в текущий активный `HEAD`; любое другое валидное имя ветки (`1..=32` символов `[A-Za-z0-9_-]`, не `"HEAD"`) создаёт коммит в указанной ветке без смены текущего `HEAD` (поле `SaveRequestOptions::select_slot` зарезервировано и сейчас не переключает `HEAD` автоматически).
> В `request_rollback` значения `""`, `"default"` и `"HEAD"` откатывают к текущему чекпоинту; при другом имени с `select_slot = true` делается checkout этой ветки/коммита, а с `select_slot = false` — откат к снимку указанного слота без переключения `HEAD`.

#### Git-подобные коммиты и ветки

- `request_commit(branch: Option<impl Into<String>>, message: impl Into<String>, queue_disk: bool, on_done)` — создаёт новый коммит в `branch` (или в активной ветке при `None`).
- `request_switch_branch(branch: impl Into<String>, create: bool, on_done)`:
  - `create = true` — создаёт новую ветку от текущего `HEAD` и переключает `HEAD` на неё **без отката мира**;
  - `create = false` — переключается на существующую ветку и **откатывает** мир к её последнему коммиту.
- `request_checkout(revision: impl Into<String>, on_done)` — переходит на ветку, относительную ревизию вроде `"HEAD~1"` или ID коммита и **откатывает** мир.

### Очередь клиентских действий (скраббинг)

- `request_scrub_start(on_done)` — запускает режим скраббинга (требует включённого `scrub_enabled`).
- `request_scrub_seek(tick: f64, on_done)` — ставит паузу и перематывает курсор скраба к нужному тику (с обрезкой в `min_tick..=anchor_tick`), обновляя рендер и `preview_scrub_tick`.
- `request_scrub_commit(overrides: Option<RollbackOverrides>, on_done)` — фиксирует выбранный кадр с опциональными одноразовыми `RollbackOverrides`.
- `request_scrub_cancel(on_done)` — отменяет скраббинг и возвращает в точку входа (`anchor_tick`).

---

## 2. Полный CLI-справочник `/rreturn api ...`

Команды работают из игрового чата, командных блоков, консоли и скриптов автоматизации.
Мутирующие операции (`rule`, `rollback`, `slot`, `scrub`) требуют прав **OP уровня 4** (`has_level_4_permission`).

### Обзор всех подкоманд

| Команда | Назначение |
|---|---|
| `/rreturn api status` | Публикует и выводит JSON `RuntimeStatusSnapshot` + `effective_policy` |
| `/rreturn api plan <slot> [checkpoint\|scrub] [overrides_json]` | Сухой прогон (dry-run): активные правила, счётчики, `skip_client_ui`, `silent_chat`, итоговая `effective_policy` |
| `/rreturn api rules` | JSON-массив `RuleSummary` всех зарегистрированных правил |
| `/rreturn api rule list` | То же, что и `api rules` |
| `/rreturn api rule add <json>` | Зарегистрировать или обновить правило по JSON-схеме |
| `/rreturn api rule remove <id>` *(или `delete`)* | Удалить правило по ID |
| `/rreturn api rule clear [mod_id]` | Удалить все правила конкретного `mod_id` или вообще все правила |
| `/rreturn api rule enable <id>` / `disable <id>` | Включить / выключить правило без удаления |
| `/rreturn api save <slot> [disk=false\|nodisk]` | Сохранить коммит/слот от имени API (`SaveReason::Api`) |
| `/rreturn api rollback <slot> [overrides_json]` | Выполнить откат (при необходимости с одноразовым `RollbackOverrides` JSON) |
| `/rreturn api slot copy <from> <to>` | Скопировать ветку/слот |
| `/rreturn api slot delete <name>` | Удалить ветку/слот (вызывает `on_slot_deleted`) |
| `/rreturn api inspect custom_states [slot]` | Показать размеры данных `StateProvider` (в байтах) в чекпоинте `[slot]` (по умолчанию `HEAD`) и в текущем скраб-кадре |
| `/rreturn api scrub status` | Клиентский JSON-статус (effective-политики в режиме `scrub = true`) |
| `/rreturn api scrub start` | Запустить скраббинг |
| `/rreturn api scrub seek <tick>` | Поставить на паузу и перейти на `<tick>` |
| `/rreturn api scrub play [speed]` | Воспроизведение скраба с заданной скоростью (по умолчанию `-1.0`) |
| `/rreturn api scrub pause` | Пауза скраббинга (`speed = 0.0`) |
| `/rreturn api scrub commit [overrides_json]` | Зафиксировать выбранный скраб-кадр с опциональным `RollbackOverrides` |
| `/rreturn api scrub cancel` | Отменить скраббинг |

---

## 3. Полная JSON-схема для `/rreturn api rule add` и `overrides_json`

### Схема `RollbackOverrides` (`<overrides_json>` в `plan`, `rollback`, `scrub commit`)

```json
{
  "slot_override": "backup_branch",
  "target_dim_override": "minecraft:overworld",
  "skip_client_ui": true,
  "silent_chat": true,
  "suppress_unloaded_chunks": false,
  "policy": {
    "world_blocks": false,
    "world_time": false,
    "client_camera": false
  },
  "extra_rules": [
    { "id": "inline:keep_hotbar", "players": [{ "selector": "anchors", "inventory": "keep_hotbar" }] }
  ]
}
```

Все поля `RollbackOverrides` опциональны.

### Схема `RuleSpec` (`/rreturn api rule add <json>`)

Обязательное поле только одно — `"id"`. Если `"mod_id"` не указан, берётся префикс из `"id"` до `':'` (или `"cmd"`).

```json
{
  "id": "mymod:custom_rule",
  "mod_id": "mymod",
  "priority": 10,
  "enabled": true,
  "mode": "both",
  "scope": "world",

  "policy": {
    "world_time": false,
    "preserve_new_player_inventory": true
  },

  "blocks": [
    {
      "region": { "dim": "minecraft:overworld", "min": [0, 64, 0], "max": [15, 80, 15] },
      "live_block": "*",
      "snapshot_block": "*",
      "action": "preserve_live",
      "affect_block_entities": false,
      "affect_ticks": false
    },
    {
      "region": { "dim": "minecraft:overworld", "center": [10.5, 65.5, 10.5], "radius": 3.5 },
      "live_block": "minecraft:lapis_block",
      "action": "set:minecraft:emerald_block"
    }
  ],

  "block_entities": [
    {
      "region": { "dim": "minecraft:overworld", "min": [4, 65, 0], "max": [4, 65, 4] },
      "block_id": "minecraft:furnace",
      "action": "keep_items"
    },
    {
      "region": "*",
      "block_id": ["minecraft:furnace", "minecraft:blast_furnace"],
      "action": { "keep_nbt_keys": ["cooking_total_time", "lit_time_remaining"] }
    }
  ],

  "entities": [
    {
      "selector": {
        "dim": "minecraft:overworld",
        "family": "mob",
        "entity_type": "minecraft:zombie",
        "tag": "boss_guard"
      },
      "action": {
        "partial": {
          "presence": true,
          "position": true,
          "velocity": false,
          "rotation": false,
          "health": false,
          "ai_and_brain": false,
          "nbt_and_equipment": false
        }
      }
    },
    {
      "selector": { "custom_name": "NPC_Merchant" },
      "action": "preserve_live"
    }
  ],

  "players": [
    {
      "selector": "anchors",
      "dimension": true,
      "position": true,
      "motion": false,
      "health": "keep_higher",
      "hunger": "preserve_on_death",
      "experience": "keep_higher",
      "inventory": { "keep_matching_items": "minecraft:nether_star" },
      "ender_chest": "preserve_live",
      "effects": { "exclude_matching": "minecraft:poison" },
      "cooldowns": false,
      "abilities": true,
      "recipe_book": false,
      "spawn_point": false,
      "advancements": false,
      "stats": false,
      "fields": { "reset_new_player_inventory": false }
    }
  ],

  "attachments": [
    {
      "holder_kind": "player",
      "dim": "*",
      "namespace": "mymod",
      "name": "quest_*",
      "action": "preserve_live"
    }
  ],

  "globals": [
    { "kind": "gamerule", "pattern": "random_tick_speed", "action": "preserve_live" },
    { "kind": "scoreboard", "pattern": "kills_*", "action": "preserve_live" },
    { "kind": "command_storage", "pattern": "mymod:*", "action": "preserve_live" },
    { "kind": "stopwatch", "pattern": "speedrun_*", "action": "restore" },
    { "kind": "bossbar", "pattern": "mymod:*", "action": "remove" },
    { "kind": "scheduled_function", "pattern": "mymod:*", "action": "preserve_live" }
  ]
}
```

### Справка значений строковых полей JSON

- **`mode`:** `"both"` *(по умолчанию)*, `"checkpoint"`, `"scrub"`.
- **`scope`:** `"process"` *(по умолчанию)*, `"world"` (`"current_world"`).
- **`blocks[].action`:** `"preserve_live"` *(по умолчанию)*, `"restore"` (`"restore_snapshot"`), `"default"`, `"set:<block_id>"`. *(Примечание: `Callback` доступен только из Rust API.)*
- **`block_entities[].action`:** `"restore"` (`"restore_snapshot"`), `"preserve"` (`"preserve_live"`, `"keep"`), `"keep_items"`, `"restore_items_keep_other"`, `{"keep_nbt_keys": [...]}`, `{"restore_only_nbt_keys": [...]}`. *(В Rust API также доступен `Callback`.)*
- **`entities[].action`:** `"restore_full"` (`"restore"`), `"preserve_live"` (`"preserve"`, `"keep"`), `"skip_despawn"`, `"restore_missing_only"`, `"remove_both"` (`"remove"`), `{"partial": { ... }}`, `"default"`. *(В Rust API также доступен `Callback`.)*
- **`players[].health` / `hunger` / `experience`:** `"overwrite"` (`"restore"`), `"preserve_live"` (`"keep"`, `"preserve"`), `"preserve_on_death"`, `"keep_higher"`, `"keep_lower"`, `"default"`.
- **`players[].inventory` / `ender_chest`:** `"overwrite"` (`"restore"`), `"preserve_live"` (`"keep"`, `"preserve"`), `"keep_hotbar"`, `"keep_armor_and_offhand"`, `{"keep_matching_items": <IdMatcher>}`, `{"keep_slots": [0, 1]}`, `{"restore_only_slots": [9, 10]}`. *(В Rust API также доступен `Callback`.)*
- **`players[].effects`:** `"overwrite"` (`"restore"`), `"preserve_live"` (`"keep"`, `"preserve"`), `{"keep_matching": <IdMatcher>}`, `{"exclude_matching": <IdMatcher>}`.
- **`attachments[].holder_kind`:** `"any"`, `"level"` (`"world"`), `"chunk"`, `"block_entity"` (`"be"`), `"entity"`, `"player"`, `"guest"`.
- **`attachments[].action`:** `"preserve_live"` *(по умолчанию)*, `"restore"` (`"restore_snapshot"`), `"clear"` (`"remove"`), `"default"`.
- **`globals[].kind`:** `"gamerule"` (`"game_rule"`), `"scoreboard"` (`"scoreboard_objective"`, `"objective"`), `"command_storage"` (`"storage"`), `"stopwatch"`, `"bossbar"`, `"scheduled_function"` (`"schedule"`).
- **`globals[].action`:** `"preserve_live"` (`"preserve"`, `"keep"`) *(по умолчанию)*, `"restore"` (`"restore_snapshot"`), `"remove"` (`"clear"`), `"default"`.
