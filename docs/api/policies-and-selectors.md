# Селекторы, `ApiTag` и ключи политик (`PolicyOverrideMap`)

Справочник строительных блоков из [src/api/selectors.rs](../../src/api/selectors.rs), [src/api/nbt.rs](../../src/api/nbt.rs) и таблицы ключей политик из [src/runtime/api/api_eval.rs](../../src/runtime/api/api_eval.rs) и [src/runtime/core/policy.rs](../../src/runtime/core/policy.rs).

---

## 1. Сопоставление идентификаторов (`IdMatcher`)

Используется для блоков, блок-сущностей, типов сущностей, предметов, эффектов, namespace/name у attachments и глобальных объектов.

| Вариант Rust | JSON-форма | Логика совпадения |
|---|---|---|
| `IdMatcher::Any` | `"*"` или `""` или `{}` | Совпадает со всем |
| `IdMatcher::Exact(s)` | `"minecraft:chest"` или `{"exact": "..."}` | Строгое равенство строки |
| `IdMatcher::Prefix(p)` | `"minecraft:oak_*"` или `{"prefix": "..."}` | Начинается с префикса |
| `IdMatcher::Namespace(ns)` | `"mymod:*"` или `{"namespace": "mymod"}` | Совпадает левая часть до `:` (`ns:name` -> `ns`) |
| `IdMatcher::OneOf(vec)` | `["a", "b"]` или `{"one_of": ["a", "b"]}` | Совпадает с любым элементом списка |
| `IdMatcher::Not(Box<IdMatcher>)` | `{"not": ...}` | Инверсия вложенного матчера |

Утилита `IdMatcher::pattern(pat: &str)`:
- `""` или `"*"` -> `Any`
- оканчивается на `":*"` -> `Namespace`
- оканчивается на `"*"` -> `Prefix`
- иначе -> `Exact`

> **Важно про эффекты зелий:** при проверке в `EffectsRestoreMode::KeepMatching` / `ExcludeMatching` RReturn автоматически нормализует короткий ID эффекта к `"minecraft:<id>"`, если в нём нет двоеточия (то есть `IdMatcher::Exact("minecraft:speed")` сработает даже если внутри движка хранится `"speed"`).
> Для `GlobalTarget::GameRule` также проверяются и полное имя (`"minecraft:random_tick_speed"`), и короткое без `"minecraft:"`.

---

## 2. Селектор измерений (`DimSelector`)

| Вариант Rust | JSON-форма | Поведение |
|---|---|---|
| `DimSelector::Any` | `"*"` или `""` | Любое измерение |
| `DimSelector::Exact(dim)` | `"minecraft:the_nether"` | Точное совпадение ID измерения |
| `DimSelector::OneOf(list)` | `["minecraft:overworld", "minecraft:the_end"]` | Любое из перечисленных |

---

## 3. Пространственный селектор (`RegionSelector`)

Позволяет ограничивать правила блоков, блок-сущностей и сущностей измерением, чанком, прямоугольником, коробкой, сферой и булевой композицией.

| Вариант Rust | Конструктор / JSON | Границы и формула |
|---|---|---|
| `RegionSelector::All` | `"*"` или `"all"` | Весь мир во всех измерениях |
| `RegionSelector::Dim(d)` | `"minecraft:overworld"` или `{"dim": "minecraft:overworld"}` | Всё измерение |
| `RegionSelector::Chunk { dim, pos }` | `{"dim": ..., "chunk": [cx, cz]}` | Чанк по координатам `(x >> 4, z >> 4)` |
| `RegionSelector::ChunkRect { dim, min, max }` | `chunk_rect(dim, a, b)` / `{"dim": ..., "min": [cx1, cz1], "max": [cx2, cz2]}` | Включительно по `cx` и `cz` |
| `RegionSelector::Box { dim, min, max }` | `box_region(dim, a, b)` / `{"dim": ..., "min": [x1, y1, z1], "max": [x2, y2, z2]}` | Включительно для блоков (`min..=max`); для сущностей проверяется блок под `floor(pos)` |
| `RegionSelector::Sphere { dim, center, radius }` | `{"dim": ..., "center": [x, y, z], "radius": r}` | Для блоков центр берётся в `pos + 0.5`; для сущностей — точная координата `pos`; при `radius < 0.0` всегда `false` |
| `RegionSelector::And(vec)` | `{"and": [...]}` | Логическое И |
| `RegionSelector::Or(vec)` | `{"or": [...]}` | Логическое ИЛИ |
| `RegionSelector::Not(Box<...>)` | `{"not": ...}` | Логическое НЕ |

**Производительность и CoW fast-path:** метод `may_intersect_chunk(&self, dim_id, cx, cz)` перед построчным обходом секций быстро отсекает чанки, которые точно не пересекают `Dim`, `Chunk`, `ChunkRect`, `Box` и `Sphere`. Для `RegionSelector::Not(...)` консервативно возвращается `true` — при комбинировании старайтесь ограничивать область через `And([Dim(...), Box(...), Not(...)])`, чтобы не терять ускорение CoW на всём измерении.

---

## 4. Селектор сущностей (`EntitySelector` и `EntityFamily`)

Все непустые поля `EntitySelector` объединяются по логическому **И**:

```rust
pub struct EntitySelector {
    pub dim: DimSelector,
    pub region: Option<RegionSelector>,           // проверяется по contains_point(dim_id, pos)
    pub uuid: Option<u128>,
    pub uuids: Vec<u128>,
    pub entity_type: IdMatcher,                   // JSON алиас: "entity_type" или "type"
    pub family: EntityFamily,                     // JSON: строка ниже
    pub scoreboard_tag: Option<String>,           // JSON алиас: "scoreboard_tag" или "tag"
    pub custom_name: Option<String>,              // JSON алиас: "custom_name" или "name"
    pub item_id: IdMatcher,
    pub attachment: Option<(IdMatcher, IdMatcher)>, // (namespace, name) (только Rust API)
}
```

### Все 21 вариант `EntityFamily`

| `EntityFamily` | Строка в JSON | Каким сущностям/контейнерам движка соответствует |
|---|---|---|
| `All` *(по умолчанию)* | любое другое / опущено | Все семейства |
| `Mob` | `"mob"`, `"mobs"` | `game.mobs` (`m.kind.id`, `custom_name`, `health`) |
| `DroppedItem` | `"dropped_item"`, `"item"`, `"items"` | `game.dropped` (`"minecraft:item"`, `item_id` = ID предмета) |
| `ExperienceOrb` | `"experience_orb"`, `"xp"`, `"orb"` | `game.orbs` (`"minecraft:experience_orb"`) |
| `Projectile` | `"projectile"`, `"projectiles"` | `game.creatures.projectiles`, `game.tridents` (`"minecraft:trident"`), `game.rockets` (`"minecraft:firework_rocket"`) |
| `Boat` | `"boat"`, `"boats"` | `game.boats` (`"minecraft:boat"`) |
| `Minecart` | `"minecart"`, `"minecarts"`, `"cart"` | `game.carts` (`e.kind.id()`) |
| `PrimedTnt` | `"primed_tnt"`, `"tnt"` | `game.tnts` (`"minecraft:tnt"`) |
| `FallingBlock` | `"falling_block"`, `"falling"` | `game.falling` (`"minecraft:falling_block"`, `item_id` = имя блока `facts.get(e.state).name`) |
| `Painting` | `"painting"` | `game.paintings` (`"minecraft:painting"`) |
| `ItemFrame` | `"item_frame"` | `game.item_frames` (`e.kind()`, `item_id` = ID вставленного предмета) |
| `ArmorStand` | `"armor_stand"` | `game.armor_stands` (`"minecraft:armor_stand"`, `custom_name`, `health`) |
| `Cushion` | `"cushion"` | `game.cushions` (`"horizon:cushion"`, `item_id` = `e.item()`) |
| `Crystal` | `"crystal"` | `game.crystals` (`"minecraft:end_crystal"`) |
| `Dragon` | `"dragon"` | `game.dragon` (`"minecraft:ender_dragon"`, позиция в мете фиксированная `[0.0, 64.0, 0.0]`) |
| `Trident` | `"trident"` | Значение есть в enum (runtime классифицирует `game.tridents` как `Projectile` с `entity_type = "minecraft:trident"`) |
| `Rocket` | `"rocket"` | Значение есть в enum (runtime классифицирует `game.rockets` как `Projectile` с `entity_type = "minecraft:firework_rocket"`) |
| `BreathCloud` | `"breath_cloud"` | Значение есть в enum (runtime классифицирует `game.breath_clouds` как `Other` с `entity_type = "minecraft:area_effect_cloud"`) |
| `OminousSpawner` | `"ominous_spawner"` | Значение есть в enum |
| `Fangs` | `"fangs"` | `game.fangs.list` (`"minecraft:evoker_fangs"`) |
| `Other` | `"other"` | `game.others` (`o.kind`) и `game.breath_clouds` (`"minecraft:area_effect_cloud"`) |

> **Подсказка по `trident`, `rocket`, `area_effect_cloud`:** надёжнее матчить их через `entity_type: IdMatcher::Exact("minecraft:trident")` / `"minecraft:firework_rocket"` / `"minecraft:area_effect_cloud"`, а не только по `family`.

> **Подсказка по `uuid` и `scoreboard_tag`:** в JSON UUID можно передавать как с дефисами, так и 32 hex-символами без дефисов. Теги скорборда (`Tags` из `persist.raw`) и `selector.attachment` проверяются по живому бэкапу/снимку уровня.

---

## 5. Селекторы игроков и Attachments

### `PlayerSelector`

| Вариант Rust | Строка/объект JSON | Совпадение |
|---|---|---|
| `PlayerSelector::All` *(по умолчанию)* | `"all"` или `"*"` | Все игроки |
| `PlayerSelector::Uuid(u128)` | `{"uuid": "..."}` | Конкретный UUID |
| `PlayerSelector::Uuids(Vec<u128>)` | *(только Rust API)* | Список UUID |
| `PlayerSelector::Name(String)` | `"Alex"` или `{"name": "Alex"}` | Сравнение без учёта регистра (`eq_ignore_ascii_case`) |
| `PlayerSelector::AnchorsOnly` | `"anchors"` / `"anchors_only"` | Только ключевые игроки (якори) |
| `PlayerSelector::NonAnchorsOnly` | `"non_anchors"` / `"non_anchors_only"` | Все, кроме якорей |

### `AttachmentSelector` и `AttachmentHolderKind`

| `AttachmentHolderKind` | JSON `holder_kind` | Что перехватывается в рантайме |
|---|---|---|
| `Any` *(по умолчанию)* | `"any"` | Любой из поддерживаемых держателей |
| `Level` | `"level"`, `"world"` | `game.world.attachments` (для каждого измерения, включая parked!) |
| `Chunk` | `"chunk"` | Примечание: в JSON поле парсится, но на уровне чанков хранятся и сливаются attachments блок-сущностей (`BlockEntity`) |
| `BlockEntity` | `"block_entity"`, `"be"` | `game.world.block_entities` (`snap.be_attachments`, с фильтром по `block_pos`) |
| `Entity` | `"entity"` | `game.entity_attachments` (с опциональным `entity_uuid`) |
| `Player` | `"player"` | `game.player_state.attachments` |
| `Guest` | `"guest"` | `g.attachments` (LAN-гости, с опциональным `entity_uuid`) |

---

## 6. Все ключи `PolicyOverrideMap` (`RollbackPolicy` + `ApiExtendedPolicy`)

Нормализация ключей при разборе (`apply_key`): обрезка пробелов, нижний регистр, замена `.` на `_` (то есть `"player.health"` и `"player_health"` эквивалентны). Значение `true` разрешает откат домена к снимку, `false` сохраняет живое состояние.

### 35 базовых ключей `RollbackPolicy`

| Канонический ключ | Алиасы | Что контролирует |
|---|---|---|
| `blocks` | `world_blocks` | Блоки чанков |
| `biomes` | — | Биомы чанков |
| `block_entities` | — | Данные блок-сущностей |
| `block_ticks` | — | Запланированные тики блоков (`OrderedTicks`) |
| `fluid_ticks` | — | Запланированные тики жидкостей |
| `block_events` | — | Очередь событий блоков (поршни, нотные блоки и т.п.) |
| `entities_presence` | `entities` | Присутствие/откат сущностей (связано также включает/выключает `vehicle_mounts`) |
| `dropped_items` | — | Выброшенные предметы (`game.dropped`) |
| `experience_orbs` | — | Сферы опыта (`game.orbs`) |
| `player_position` | `position` | Координаты, поворот и измерение игрока |
| `player_motion` | `motion` | Скорость, полёт/элитры, дистанция падения, импульсы |
| `player_health` | `health` | Здоровье, абсорбция, огонь, воздух, заморозка |
| `player_hunger` | `hunger` | Голод, насыщение, истощение |
| `player_experience` | `experience`, `xp` | Опыт, уровень и `xp_seed` |
| `player_inventory` | `inventory` | Основной инвентарь, броня, вторая рука, активный слот |
| `player_ender_chest` | `ender_chest` | Эндер-сундук игрока |
| `player_potion_effects` | `effects` | Активные эффекты зелий |
| `player_cooldowns` | `cooldowns` | Кулдауны предметов и щита |
| `player_abilities` | `abilities` | Игровой режим, полёт, неуязвимость, скорость |
| `player_recipe_book` | `recipe_book` | Книга рецептов |
| `player_spawn_point` | `spawn_point` | Точка возрождения игрока |
| `player_stats` | `stats` | Статистика игрока (`stats/*.json` и события) |
| `reset_new_player_inventory` | `newcomer_inventory`, инверсно: `preserve_new_player_inventory` | Сбрасывать ли инвентарь игрока, подключившегося уже после чекпоинта (`preserve_new_player_inventory: true` ставит `reset_new_player_inventory = false`) |
| `world_time` | `time` | `game_time`, `day_time`, скорость/пауза часов и пакет `SetTime` |
| `world_weather` | `weather` | Дождь/гроза и таймеры погоды |
| `world_raids` | `raids` | Активные рейды и состояния патрулей/омена |
| `world_dragon_fight` | `dragon_fight` | Бой с драконом Края и `dragon_fight.dat` |
| `world_scoreboard` | `scoreboard` | Таблица счёта (при установке через `PolicyOverrideMap` также синхронно переключает `command_storage` и `stopwatches`) |
| `world_level_rng` | `level_rng`, `rng` | Состояние ГСЧ уровня и последовательностей (`rand_sequences`, также синхронно переключает `det_rng`) |
| `world_difficulty` | `difficulty` | Сложность мира и блокировка сложности |
| `world_spawn` | `spawn` | Точка спавна мира |
| `server_bossbars` | `bossbars` | Серверные боссбары |
| `server_forced_chunks` | `forced_chunks` | Принудительно прогруженные чанки (`/forceload`) |
| `server_world_border` | `world_border`, `border` | Граница мира |
| `server_game_rules` | `game_rules`, `rules` | Игровые правила (`GameRules`) и clock-состояние `/tick` |

### 19 расширенных ключей `ApiExtendedPolicy` (по умолчанию `true`, если не привязаны к базе)

| Канонический ключ | Алиасы | Значение по умолчанию | Что контролирует |
|---|---|---|---|
| `entity_attachments` | — | `true` | Horizon attachments на сущностях |
| `player_attachments` | — | `true` | Horizon attachments на локальном игроке |
| `guest_attachments` | — | `true` | Horizon attachments на LAN-гостях |
| `be_attachments` | `block_entity_attachments` | `true` | Horizon attachments на блок-сущностях |
| `world_attachments` | `level_attachments` | `true` | Horizon attachments на уровнях/измерениях |
| *(группа)* `attachments` | — | — | Одновременно ставит все 5 флагов `*_attachments` |
| `scheduled_functions` | `schedule` | `true` | Отложенные функции (`/schedule`) |
| `command_storage` | `storage` | `= core.world_scoreboard` | Хранилище команд (`/data ... storage`) |
| `stopwatches` | — | `= core.world_scoreboard` | Секундомеры (`/stopwatch`) |
| `wandering_trader` | `trader` | `true` | Таймер и данные странствующего торговца |
| `sculk` | — | `true` | `sculk.tracker` и `sculk.darkness` |
| `unloaded_chunks` | — | `true` | Восстановление/перехват выгруженных с диска чанков при дисковом откате (или `suppress_unloaded_chunks: true` в `RollbackOverrides`) |
| `future_region_files` | `region_files` | `true` | Удаление региональных `.mca`-файлов, созданных в будущей временной ветке после чекпоинта |
| `advancements` | — | `true` | Откат достижений и `native_advancement_grants` |
| `client_ui` | `ui` | `true` | Клиентский UI откат (открытые экраны/меню; если `false`, выставляет `skip_client_ui = true`) |
| `client_chat` | `chat` | `true` | Откат журнала чата клиента |
| `client_camera` | `camera`, `perspective` | `true` | Откат режима камеры/перспективы и `fov` клиента |
| `vehicle_mounts` | `vehicles` | `= core.entities_presence` | Восстановление посадки игроков/гостей на транспорт (`vehicle`) |
| `det_rng` | — | `= core.world_level_rng` | Сброс/восстановление детерминированного PRNG (`DET_RNG_UNIQUIFIER`, кэши `det_rng.rs`) |

---

## 7. Представление NBT в API (`ApiTag`)

`rreturn::api::ApiTag` — чистая Rust-структура без зависимостей на внутренние типы Horizon:

```rust
pub enum ApiTag {
    End,
    Byte(i8),
    Short(i16),
    Int(i32),
    Long(i64),
    Float(f32),
    Double(f64),
    ByteArray(Vec<u8>),
    String(String),
    List(Vec<ApiTag>),
    Compound(BTreeMap<String, ApiTag>),
    IntArray(Vec<i32>),
    LongArray(Vec<i64>),
}
```

### Методы `ApiTag`

- **Создание и доступ к `Compound`:** `ApiTag::compound(entries)`, `is_compound()`, `as_compound()`, `as_compound_mut()`, `get(key)`, `get_mut(key)`, `insert(key, val)`, `remove(key)`.
- **Вложенные пути через точку:**
  - `get_dotted("ForgeData.mymod.mana") -> Option<&ApiTag>`
  - `set_dotted("ForgeData.mymod.mana", ApiTag::from(100i32)) -> bool` *(создаёт отсутствующие промежуточные `Compound`; при пустом пути заменяет весь корень)*
  - `remove_dotted("ForgeData.mymod.mana") -> Option<ApiTag>`
- **Доступ к `List`:** `as_list()`, `as_list_mut()`.
- **Безопасное извлечение примитивов:** `as_bool()`, `as_i64()`, `as_i32()`, `as_f64()`, `as_f32()`, `as_str()`.
- **Конверсии `From<T>`:** поддерживаются `bool`, `i8`, `i16`, `i32`, `i64`, `f32`, `f64`, `&str`, `String`.
