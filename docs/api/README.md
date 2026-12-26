# RReturn Mod API

Публичный API мода **RReturn** (`rreturn::api`, версия `API_VERSION = 1`) позволяет сторонним нативным модам Horizon, скриптам и командам точечно контролировать весь конвейер временной шкалы: чекпоинты, ветки/коммиты, автоматические откаты при смерти и интерактивный скраббинг (`U`).

---

## Содержание документации

1. **[Подключение, архитектура и быстрый старт](README.md)** *(текущий файл)* — зависимость в `horizon-mod.toml`, потоковая модель, `Scope`, `TimelineMode`, приоритеты и готовый пример мода.
2. **[Селекторы, `ApiTag` и ключи политик](policies-and-selectors.md)** — `IdMatcher`, `DimSelector`, `RegionSelector`, `EntitySelector` (`EntityFamily`), `PlayerSelector`, `AttachmentSelector`, таблица всех 35 базовых и 19 расширенных ключей `PolicyOverrideMap`, дерево NBT `ApiTag`.
3. **[Правила фильтрации и слияния (`RuleBuilder` / `RuleSpec`)](rules.md)** — точечное управление блоками, блок-сущностями, сущностями, игроками, Horizon attachments и глобальными структурами (`GameRules`, scoreboard, storage, stopwatches, bossbars, scheduled functions).
4. **[Перехватчики и состояние модов (`TimelineInterceptor` и `StateProvider`)](hooks-and-state.md)** — вето на сохранение/откат/скраб, перенаправление и отмена отката при смерти, сериализация собственных данных мода в `.rrbin` и покадровый скраббинг.
5. **[Очередь действий, статус и CLI `/rreturn api`](actions-and-cli.md)** — программные вызовы `request_*`, ветки/коммиты, `RuntimeStatusSnapshot`, `PlanPreview` и полная JSON-схема консольных команд `/rreturn api ...`.

---

## Подключение из другого нативного мода Horizon

По правилам Horizon зависимости между модами объявляются в `horizon-mod.toml`, **а не в `Cargo.toml`**. Лаунчер сам подключает библиотеку по ID мода как Rust-зависимость, так что в коде можно сразу импортировать `rreturn::api::prelude::*`.

### Обязательная зависимость

```toml
# horizon-mod.toml вашего мода
[dependencies]
rreturn = "^0.2"
```

### Опциональная интеграция

Если ваш мод должен работать и без RReturn, добавьте `optional = true` и оборачивайте вызовы в `mod_api::if_installed!`:

```toml
# horizon-mod.toml
[dependencies]
rreturn = { version = "^0.2", optional = true }
```

```rust
use mod_api::{Hooks, ServerHost, ServerStartedEvent};

#[derive(Default)]
struct MyMod;

#[mod_api::horizon_mod]
impl Hooks for MyMod {
    fn server_started(&self, host: &mut dyn ServerHost, _: &mut ServerStartedEvent) {
        mod_api::if_installed!(host, rreturn, {
            use rreturn::api::prelude::*;
            assert_eq!(API_VERSION, 1);

            let rule = RuleBuilder::new("mymod", "preserve_mana_obelisk")
                .priority(50)
                .scope(Scope::CurrentWorld)
                .preserve_block_type(IdMatcher::pattern("mymod:mana_obelisk"))
                .preserve_attachment("mymod", "*")
                .build();
            let _handle = register_rule(rule);
        });
    }
}
```

> **Примечание о `order`:** По умолчанию в `[dependencies]` порядок диспетчеризации — `"after"`, поэтому ваш мод гарантированно загружается после `rreturn` и может регистрировать правила прямо в `Hooks::register` или на старте сервера/мира.

---

## Архитектура и модель выполнения

Весь публичный интерфейс в [src/api/mod.rs](../../src/api/mod.rs) спроектирован как чистый потокобезопасный Rust-слой без прямых ссылок на внутренние `!Send + !Sync` структуры движка Horizon:

1. **Единый глобальный хаб (`HUB`) с быстрыми атомарными флагами.**
   Когда активных правил, перехватчиков, провайдеров или отложенных задач нет, внутренние атомарные флаги (`HAS_RULES`, `HAS_INTERCEPTORS`, `HAS_PROVIDERS`, `HAS_SERVER_ACTIONS`, `HAS_CLIENT_ACTIONS`) позволяют горячему пути отката RReturn обходиться без блокировок и копирований.
2. **Асинхронная очередь действий на границы тиков:**
   - Серверные команды (`request_save`, `request_rollback`, `request_commit`, `request_switch_branch`, `request_checkout`, `request_slot_copy`, `request_slot_delete`) складываются в очередь и исполняются на серверном потоке внутри `handle_server_tick` (см. `api_process_pending_server_actions`).
   - Клиентские команды (`request_scrub_start`, `request_scrub_seek`, `request_scrub_commit`, `request_scrub_cancel`) складываются в клиентскую очередь и исполняются на клиенте внутри `handle_tick` (см. `api_process_pending_client_actions`).
   - Уведомление о результате приходит через коллбэк `Option<Box<dyn FnOnce(ActionOutcome) + Send>>`.
3. **Периодическая публикация статуса:**
   `RuntimeStatusSnapshot` автоматически обновляется при старте/остановке сервера, после выполнения queued-действий, после каждого отката и каждые `5` серверных тиков (`game_time % 5 == 0`). Вызов `rreturn::api::runtime_status()` читает последний опубликованный снимок мгновенно и без обращения к серверному потоку.

---

## Время жизни (`Scope`) и изоляция режимов (`TimelineMode`)

### `Scope`

| Вариант | Когда очищается | Когда использовать |
|---|---|---|
| `Scope::Process` *(по умолчанию)* | Живёт весь процесс игры | Базовая совместимость вашего мода (например, глобально защищённые блоки/attachments в `Hooks::register`) |
| `Scope::CurrentWorld` | Автоматически удаляется при закрытии/смене мира (`WorldPhase::Unloading` -> `prune_world_scoped()`) | Временные правила для конкретной сессии/арены/данжа, чтобы не утечь в другой мир |

> При закрытии мира `prune_world_scoped()` также очищает невыполненные очереди `server_actions`, `client_actions` и сбрасывает `status` на значения по умолчанию.

### `TimelineMode`

RReturn жёстко изолирует обычный откат чекпоинтов (`F8`/`F7`/автосохранение/смерть) от интерактивной перемотки (`U`, скраббинг):

| Вариант | Чекпоинт / Откат / Смерть | Интерактивный скраббинг (`U`) |
|---|---|---|
| `TimelineMode::Checkpoint` | Да | Нет |
| `TimelineMode::Scrub` | Нет | Да |
| `TimelineMode::Both` *(по умолчанию)* | Да | Да |

Если вашему моду нужно разрешить сохранять инвентарь или не откатывать арену только при скраббинге (или, наоборот, только при обычном откате), задавайте `.mode(TimelineMode::Scrub)` или `.mode(TimelineMode::Checkpoint)`.

---

## Порядок срабатывания приоритетов

1. Зарегистрированные правила (`RuleSpec`) и перехватчики (`TimelineInterceptor`) сортируются по **убыванию `priority`** (больше число = выше приоритет); при равном `priority` раньше идёт элемент с меньшим порядковым номером регистрации (`seq`).
2. При сборке `ApiExecutionPlan` политики `PolicyOverrideMap` накладываются от **низшего** приоритета к **высшему**, поэтому более высокий приоритет побеждает. Одноразовый `RollbackOverrides.policy` применяется самым последним и перекрывает любые зарегистрированные правила.
3. Для правил уровня элементов (`blocks`, `block_entities`, `entities`, `attachments`, `globals`) правила перебираются от высшего приоритета к низшему и останавливаются на **первом** решении, отличном от `Default`.

---

## Сквозной пример: RPG-мод с собственной системой маны и босс-ареной

```rust
use rreturn::api::prelude::*;
use std::sync::{Arc, atomic::{AtomicI32, Ordering}};

struct ManaState {
    mana: Arc<AtomicI32>,
}

impl StateProvider for ManaState {
    fn id(&self) -> &str {
        "rpgmod:mana_pool"
    }

    fn scope(&self) -> Scope {
        Scope::CurrentWorld
    }

    fn capture(&self, _ctx: &CaptureStateContext) -> Option<Vec<u8>> {
        Some(self.mana.load(Ordering::Relaxed).to_le_bytes().to_vec())
    }

    fn restore(&self, _ctx: &RestoreStateContext, payload: Option<&[u8]>) {
        let restored = payload
            .and_then(|b| <[u8; 4]>::try_from(b).ok())
            .map(i32::from_le_bytes)
            .unwrap_or(100);
        self.mana.store(restored, Ordering::Relaxed);
    }

    fn capture_scrub_tick(&self, _tick: i64) -> Option<Vec<u8>> {
        Some(self.mana.load(Ordering::Relaxed).to_le_bytes().to_vec())
    }

    fn preview_scrub_tick(&self, _tick: i64, payload: Option<&[u8]>) {
        if let Some(Ok(arr)) = payload.map(<[u8; 4]>::try_from) {
            let _preview_mana = i32::from_le_bytes(arr);
            // Обновляем HUD превью без перезаписи постоянной логики до commit
        }
    }
}

struct ArenaDeathGuard {
    in_duel: Arc<std::sync::atomic::AtomicBool>,
}

impl TimelineInterceptor for ArenaDeathGuard {
    fn id(&self) -> &str {
        "rpgmod:arena_guard"
    }

    fn priority(&self) -> i32 {
        100
    }

    fn scope(&self) -> Scope {
        Scope::CurrentWorld
    }

    fn on_death_intercepted(&self, ctx: &mut DeathInterceptContext) -> DeathDecision {
        if self.in_duel.load(Ordering::Acquire) {
            // В дуэли отменяем автооткат при смерти
            return DeathDecision::CancelRollback("active duel".into());
        }
        // Либо точечно переопределяем откат только для этой смерти
        let mut ov = RollbackOverrides::default();
        ov.policy.insert("world_time", false);
        ctx.overrides = Some(ov);
        DeathDecision::Proceed
    }
}

pub fn init_rpg_integration(mana: Arc<AtomicI32>, in_duel: Arc<std::sync::atomic::AtomicBool>) {
    let mut player_rule = PlayerRule {
        selector: PlayerSelector::AnchorsOnly,
        inventory: InventoryRestoreMode::KeepHotbar,
        experience: PlayerFieldAction::KeepHigher,
        effects: EffectsRestoreMode::ExcludeMatching(IdMatcher::pattern("rpgmod:curse_*")),
        ..Default::default()
    };
    player_rule.fields.insert("player_spawn_point", false);

    let spec = RuleBuilder::new("rpgmod", "core_rules")
        .priority(50)
        .scope(Scope::CurrentWorld)
        .player_rule(player_rule)
        .global_rule(
            GlobalTarget::ScoreboardObjective(IdMatcher::pattern("rpg_kills")),
            GlobalAction::PreserveLive,
        )
        .preserve_attachment("rpgmod", "quest_flags")
        .build();

    register_rule(spec);
    register_state_provider(Arc::new(ManaState { mana }));
    register_interceptor(Arc::new(ArenaDeathGuard { in_duel }));
}
```
