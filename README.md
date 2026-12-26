**[English](README.md) · [Русский](README.ru.md)**

Timeline rewind and checkpoint rollback mod for [Horizon](https://github.com/horizon-rust/horizon).
Rewinds world chunks, entities, block entities, scheduled ticks, RNG state, dimensions, and player state to checkpoints or interactively via mouse-wheel timeline scrubbing.

`build.rs` compiles modular `src/runtime/*.rs`, verifies mixins from `horizon-mod.toml`, and builds a deterministic flat package `target/rreturn-<version>.hmod`.

```sh
cargo build
```

Install `target/rreturn-<version>.hmod` and build into a Horizon instance:

```sh
cp target/rreturn-*.hmod ~/.local/share/horizon/horizon-native-mods/
horizon-launcher native-build --trust-native-code
```

Or automatically deploy the package to the active launcher instance:

```sh
python3 tools/build/package.py --deploy
horizon-launcher native-build --trust-native-code
```

| Input / Command | Description |
|---|---|
| `U` / Mouse Wheel | Interactive timeline scrub (rewind time, hold/toggle, confirm with `Enter`) |
| `/rreturn scrub <start\|commit\|cancel\|step>` | CLI controls for sub-tick timeline scrubbing |
| `F7` / `/rreturn set [slot]` | Save checkpoint to `slot` (default: `default`) |
| `F8` / `/rreturn load [slot]` | Roll back world and player state to `slot` |
| `/rreturn anchor mode <mode>` | Set key player mode (`manual`, `everyone`, `rotating`) |
| `M` / `/rreturn menu` | Open RReturn settings and player configuration menu |
| `/rreturn anchor cooldown <sec>` | Set rollback cooldown in seconds (`0` disables cooldown) |
| `/rreturn slot <list\|save\|load\|select\|delete> [name]` | Manage named checkpoint slots |
| `/rreturn policy <get\|set\|reset> [field] [bool]` | Inspect or update rollback policy flags |
| `/rreturn autosave <on\|off\|interval\|adaptive> [sec]` | Configure automatic checkpoints |
| `/rreturn f3 [on\|off]` | Toggle F3+B mob hitbox color comparison against the previous loop |
| `/rreturn status` / `/rreturn json` / `/rreturn metrics` | Status and threat metrics (text or JSON) |
| `/rreturn bench` | Show timing breakdown of the last rollback |
| `/rreturn api <status\|plan\|rule\|...>` | Programmatic & CLI mod control ([API docs](docs/api/README.md)) |

```sh
python3 tools/build/pr_ready.py --quick
python3 tools/e2e/rreturn_e2e.py --fast
python3 tools/e2e/rreturn_e2e.py
python3 tools/bench/rreturn_bench.py
python3 tools/bench/rreturn_spark.py --record 5
```

[GPL-3.0-only](LICENSE).