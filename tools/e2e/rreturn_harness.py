import json
import os
import shutil
import socket
import subprocess
import tempfile
import threading
import time
from pathlib import Path

DEFAULT_SOCKET = Path(os.environ.get("HORIZON_CONTROL", f"/run/user/{os.getuid()}/horizon-control.sock"))
DEFAULT_INSTANCE = os.environ.get("HORIZON_INSTANCE") or "rreturn"
LAUNCHER_BIN = shutil.which("horizon-launcher") or "/usr/lib/horizon-launcher/horizon-launcher"
DEFAULT_CONNECT_TIMEOUT = int(os.environ.get("HORIZON_CONNECT_TIMEOUT", "45"))
DEFAULT_READY_TIMEOUT = int(os.environ.get("HORIZON_READY_TIMEOUT", "60"))

_THREAD_LOCAL = threading.local()
_UNSET = object()


def get_thread_game_dir():
    return getattr(_THREAD_LOCAL, "game_dir", None)


def set_thread_game_dir(path):
    prev = getattr(_THREAD_LOCAL, "game_dir", None)
    _THREAD_LOCAL.game_dir = Path(path) if path is not None else None
    return prev


def _tail_log(log_path, max_lines=40):
    if not log_path:
        return "(no client log path)"
    p = Path(log_path)
    if not p.is_file():
        return f"(no client log at {p})"
    lines = p.read_text(encoding="utf-8", errors="replace").splitlines()
    if not lines:
        return f"(empty client log at {p})"
    return "\n".join(lines[-max_lines:])


def default_saves_dir(instance=DEFAULT_INSTANCE):
    thread_gd = get_thread_game_dir()
    if thread_gd is not None:
        return Path(thread_gd) / "saves"
    game_dir = os.environ.get("HORIZON_GAME_DIR")
    if game_dir:
        return Path(game_dir) / "saves"
    horizon_home = os.environ.get("HORIZON_HOME")
    if horizon_home:
        return Path(horizon_home) / "saves"
    data_home = Path(os.environ.get("XDG_DATA_HOME", Path.home() / ".local/share"))
    eff_instance = instance or DEFAULT_INSTANCE
    if eff_instance == "horizon":
        return data_home / "horizon" / "saves"
    return data_home / "horizon" / "instances" / eff_instance / "saves"


def make_isolated_socket(prefix="rreturn_iso"):
    return Path(tempfile.gettempdir()) / f"{prefix}_{os.getpid()}_{int(time.time() * 1000)}.sock"


def cleanup_stale_sockets(prefix="rreturn_"):
    tmp = Path(tempfile.gettempdir())
    removed = 0
    for sock_path in tmp.glob(f"{prefix}*.sock"):
        try:
            s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
            s.settimeout(2.0)
            s.connect(str(sock_path))
            s.sendall(b"quit\n")
            s.close()
        except OSError:
            pass
        try:
            sock_path.unlink(missing_ok=True)
            removed += 1
        except OSError:
            pass
    return removed


def purge_test_worlds_on_disk(instance=DEFAULT_INSTANCE):
    s_dir = default_saves_dir(instance)
    if not s_dir.is_dir():
        return
    for entry in s_dir.iterdir():
        if entry.is_dir() and (
            entry.name.startswith("rreturn_e2e_") or entry.name.startswith("rreturn_bench_")
        ):
            shutil.rmtree(entry, ignore_errors=True)


class RReturnHarness:
    cleanup_stale_sockets = staticmethod(cleanup_stale_sockets)

    def __init__(
        self,
        socket_path=None,
        instance=None,
        world=None,
        attach_live=False,
        game_dir=None,
        isolate_dir=True,
    ):
        if socket_path is None:
            self.socket_path = DEFAULT_SOCKET if attach_live else make_isolated_socket()
            self._owns_socket = not attach_live
        else:
            self.socket_path = Path(socket_path)
            self._owns_socket = self.socket_path != DEFAULT_SOCKET
        self.instance = instance or DEFAULT_INSTANCE
        self.game_dir = None
        self._owns_game_dir = False
        self._prev_thread_game_dir = _UNSET
        if not attach_live and self.socket_path != DEFAULT_SOCKET:
            if game_dir is not None:
                self.game_dir = Path(game_dir)
            elif get_thread_game_dir() is not None:
                self.game_dir = get_thread_game_dir()
            elif os.environ.get("HORIZON_GAME_DIR"):
                self.game_dir = Path(os.environ["HORIZON_GAME_DIR"])
            elif os.environ.get("HORIZON_CLIENT_BIN"):
                self.game_dir = None
            elif isolate_dir:
                self.game_dir = Path(tempfile.mkdtemp(prefix="rreturn_e2e_gd_"))
                self._owns_game_dir = True
                self._prev_thread_game_dir = set_thread_game_dir(self.game_dir)
        if world is None:
            world = f"rreturn_e2e_{int(time.time())}_{os.getpid()}"
        self.world = world
        self.sock = None
        self.proc = None
        self.player_dir = None
        self.log_path = None
        self.launched_new_process = False
        self.created_worlds = {self.world}
        self.current_test_id = 0
        self._rx_buf = b""

    def __enter__(self):
        return self

    def __exit__(self, exc_type, exc_val, exc_tb):
        if self.launched_new_process:
            self.stop_instance()
        else:
            self.close()
        return False

    def connect(self, timeout=None, auto_launch=True):
        eff_timeout = max(timeout or DEFAULT_CONNECT_TIMEOUT, DEFAULT_CONNECT_TIMEOUT)
        start = time.time()
        launched = False
        while time.time() - start < eff_timeout:
            if self.proc is not None:
                rc = self.proc.poll()
                if rc is not None:
                    raise RuntimeError(
                        f"horizon-client exited ({rc}) before control socket {self.socket_path} opened:\n"
                        f"{_tail_log(self.log_path)}"
                    )
            if self.socket_path.exists():
                try:
                    s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
                    s.connect(str(self.socket_path))
                    s.settimeout(30.0)
                    self.sock = s
                    self.launched_new_process = launched
                    return True
                except (socket.error, ConnectionRefusedError):
                    if not launched and (time.time() - start > 1.0):
                        try:
                            self.socket_path.unlink(missing_ok=True)
                        except OSError:
                            pass
            elif auto_launch and not launched and (self._owns_socket or time.time() - start > 1.5):
                print(f"[Harness] Socket {self.socket_path} not found, launching isolated world '{self.world}'...")
                if self.player_dir is None:
                    self.player_dir = Path(tempfile.mkdtemp(prefix="rreturn_player_"))
                self.log_path = self.socket_path.with_suffix(".log")
                self.proc = launch_game(
                    instance=self.instance,
                    world=self.world,
                    offscreen=True,
                    socket_path=self.socket_path,
                    player_dir=self.player_dir,
                    log_path=self.log_path,
                    game_dir=self.game_dir,
                )
                launched = True
            time.sleep(0.4)
        raise TimeoutError(
            f"Could not connect to socket {self.socket_path} after {eff_timeout}s\n"
            f"{_tail_log(self.log_path)}"
        )

    def exit_to_title(self, timeout=30):
        try:
            deadline = time.monotonic() + max(5.0, float(timeout))
            st = self.state()
            scr = st.get("screen")
            if scr == "title":
                return True
            if scr not in ("paused", "playing", None):
                try:
                    self.raw_send("key esc tap")
                    time.sleep(0.15)
                    st = self.state()
                    scr = st.get("screen")
                except Exception:
                    pass
            # Pausing while terrain_loading is still True freezes ticking on Horizon
            # and prevents the pause menu buttons from ever drawing.
            while time.monotonic() < deadline:
                hst = self.raw_send("status")
                if not (isinstance(hst, dict) and hst.get("terrain_loading")):
                    break
                if scr == "paused":
                    self.raw_send("resume")
                    scr = "playing"
                time.sleep(0.15)
                scr = self.state().get("screen")
                if scr == "title":
                    return True
            if scr != "paused":
                self.raw_send("pause")
                time.sleep(0.2)
            clicked = False
            while time.monotonic() < deadline and not clicked:
                for slug in ("save-and-quit-to-title", "сохранить-и-выйти", "disconnect"):
                    res = self.raw_send(f"click {slug}")
                    if isinstance(res, dict) and not res.get("error"):
                        clicked = True
                        break
                if clicked:
                    break
                scr_info = self.screen()
                btns = [
                    b
                    for b in (scr_info.get("buttons") or [])
                    if b.get("enabled", True) and float(b.get("w", 0.0)) >= 150.0
                ]
                if btns:
                    target = max(btns, key=lambda b: float(b.get("y", 0.0)))
                    cx = int(round(float(target["x"]) + float(target["w"]) * 0.5))
                    cy = int(round(float(target["y"]) + float(target["h"]) * 0.5))
                    res = self.raw_send(f"click-at {cx} {cy}")
                    clicked = not (isinstance(res, dict) and res.get("error"))
                    if clicked:
                        break
                if self.state().get("screen") == "title":
                    return True
                time.sleep(0.2)
            if not clicked:
                return False
            rem = max(5, int(deadline - time.monotonic()))
            wait_res = self.raw_send(f"wait-for screen title --timeout {rem}")
            if isinstance(wait_res, dict) and wait_res.get("error"):
                return False
            return True
        except Exception:
            return False

    def open_world(self, world_name, seed=12345, mode=None, timeout=90):
        eff_timeout = max(timeout, DEFAULT_READY_TIMEOUT)
        self.world = world_name
        self.created_worlds.add(world_name)
        if not self.exit_to_title(timeout=max(30, min(eff_timeout, 45))):
            raise RuntimeError(f"Failed to exit current world to title before opening '{world_name}'")
        cmd = f"open {world_name} {int(seed)}"
        if mode and mode != "survival":
            cmd += f" {mode}"
        res = self.raw_send(cmd)
        try:
            self.raw_send(f"wait-for loaded --timeout {int(eff_timeout)}")
        except Exception:
            pass
        self.wait_ready(timeout=eff_timeout)
        return res

    def cleanup_worlds(self, keep_worlds=False):
        if keep_worlds:
            return
        self.exit_to_title(timeout=30)
        saves = default_saves_dir(self.instance)
        candidates = set(self.created_worlds)
        if saves.is_dir():
            for entry in saves.iterdir():
                if entry.is_dir() and (
                    entry.name.startswith("rreturn_e2e_") or entry.name.startswith("rreturn_bench_")
                ):
                    candidates.add(entry.name)
        for w_name in sorted(candidates):
            if not w_name.startswith("rreturn_"):
                continue
            try:
                self.raw_send(f"world-delete {w_name} --confirm")
            except Exception:
                pass
            w_path = saves / w_name
            if w_path.exists():
                shutil.rmtree(w_path, ignore_errors=True)
        purge_test_worlds_on_disk(self.instance)

    def close(self):
        self._rx_buf = b""
        if self.sock:
            try:
                self.sock.close()
            except Exception:
                pass
            self.sock = None

    def stop_instance(self, keep_worlds=False):
        self.cleanup_worlds(keep_worlds=keep_worlds)
        try:
            self.quit()
        except Exception:
            pass
        self.close()
        if self.proc is not None:
            try:
                self.proc.wait(timeout=15)
            except Exception:
                try:
                    self.proc.kill()
                except Exception:
                    pass
            self.proc = None
        if self._owns_socket and self.socket_path.exists():
            try:
                self.socket_path.unlink(missing_ok=True)
            except OSError:
                pass
        if self.log_path is not None and Path(self.log_path).exists():
            try:
                Path(self.log_path).unlink(missing_ok=True)
            except OSError:
                pass
            self.log_path = None
        if not keep_worlds:
            purge_test_worlds_on_disk(self.instance)
        if self.player_dir is not None and self.player_dir.exists():
            shutil.rmtree(self.player_dir, ignore_errors=True)
            self.player_dir = None
        if self._prev_thread_game_dir is not _UNSET:
            set_thread_game_dir(self._prev_thread_game_dir)
            self._prev_thread_game_dir = _UNSET
        if self._owns_game_dir and self.game_dir is not None and not keep_worlds:
            if self.game_dir.exists():
                shutil.rmtree(self.game_dir, ignore_errors=True)
            self.game_dir = None

    def restart_instance(self, world_name=None, keep_worlds=False, timeout=90):
        was_owned_gd = self._owns_game_dir
        target_world = world_name or self.world
        self.stop_instance(keep_worlds=keep_worlds)
        if was_owned_gd and self.game_dir is None:
            self.game_dir = Path(tempfile.mkdtemp(prefix="rreturn_e2e_gd_"))
            self._prev_thread_game_dir = set_thread_game_dir(self.game_dir)
        self.world = target_world
        self.created_worlds = {self.world}
        self.launched_new_process = False
        self.connect(timeout=max(60, int(timeout)))
        self.wait_ready(timeout=max(60, int(timeout)))
        return self.world

    def raw_send(self, line):
        if not self.sock:
            self.connect()
        msg = (line.strip() + "\n").encode("utf-8")
        try:
            self.sock.sendall(msg)
            while True:
                nl = self._rx_buf.find(b"\n")
                if nl != -1:
                    raw = self._rx_buf[:nl]
                    self._rx_buf = self._rx_buf[nl + 1 :]
                    return json.loads(raw.decode("utf-8"))
                chunk = self.sock.recv(8192)
                if not chunk:
                    raise ConnectionResetError("Socket closed by remote")
                self._rx_buf += chunk
        except Exception:
            self._rx_buf = b""
            raise

    def command(self, cmd):
        cmd = cmd.strip()
        if not cmd.startswith("/"):
            cmd = "/" + cmd
        return self.raw_send(f"command {cmd}")

    def rreturn(self, subcmd):
        res = self.command(f"rreturn {subcmd}")
        chat = res.get("chat", [])
        if chat:
            latest = chat[0]
            try:
                return json.loads(latest)
            except Exception:
                pass
            start = latest.find("{")
            if start != -1:
                try:
                    val, _ = json.JSONDecoder().raw_decode(latest[start:])
                    return val
                except Exception:
                    pass
            return latest
        return res

    def state(self):
        return self.raw_send("state")

    def status(self):
        return self.raw_send("status")

    def inventory(self):
        return self.raw_send("inventory")

    def screen(self):
        return self.raw_send("screen")

    def open_inventory(self):
        return self.raw_send("open-inventory")

    def close_screen(self):
        return self.raw_send("close")

    def click_slot(self, slot, right=False, shift=False):
        cmd = f"click-slot {int(slot)}"
        if right:
            cmd += " right"
        if shift:
            cmd += " shift"
        return self.raw_send(cmd)

    def select_slot(self, slot):
        return self.raw_send(f"select {slot}")

    def use_item(self, hold=None):
        if hold is not None:
            return self.raw_send(f"use-item --hold {hold}")
        return self.raw_send("use-item")

    def interact(self, x, y, z, face=None):
        cmd = f"interact {int(x)} {int(y)} {int(z)}"
        if face:
            cmd += f" {face}"
        return self.raw_send(cmd)

    def interact_entity(self, entity_id):
        return self.raw_send(f"interact-entity {int(entity_id)}")

    def block(self, x, y, z):
        return self.raw_send(f"block {int(x)} {int(y)} {int(z)}")

    def ensure_loaded(self, x, y, z, timeout_ticks=600):
        bx, by, bz = int(x), int(y), int(z)
        steps = max(1, timeout_ticks // 2)
        for _ in range(steps):
            b = self.block(bx, by, bz)
            if b.get("loaded") is True:
                return b
            self.wait(2)
        raise RuntimeError(f"Chunk at ({bx}, {by}, {bz}) did not load within {timeout_ticks} ticks")

    def check_if(self, condition):
        marker = "rreturn_cond_pass_marker"
        res = self.command(f"execute if {condition} run say {marker}")
        chat = res.get("chat", [])
        return any(marker in line for line in chat)

    def has_entity(self, selector):
        return self.check_if(f"entity {selector}")

    def data_get_block(self, x, y, z, path=""):
        suffix = f" {path}" if path else ""
        res = self.command(f"data get block {int(x)} {int(y)} {int(z)}{suffix}")
        return "\n".join(res.get("chat", []))

    def data_get_entity(self, selector, path=""):
        suffix = f" {path}" if path else ""
        res = self.command(f"data get entity {selector}{suffix}")
        return "\n".join(res.get("chat", []))

    def entities(self, radius=64, entity_type=None):
        cmd = f"entities {radius}"
        if entity_type:
            cmd += f" {entity_type}"
        return self.raw_send(cmd)

    def tp(self, x, y, z, timeout_ticks=600):
        res = self.command(f"tp @s {x} {y} {z}")
        self.ensure_loaded(x, y, z, timeout_ticks=timeout_ticks)
        return res

    def wait(self, ticks=5):
        return self.raw_send(f"wait {int(ticks)}")

    def save(self):
        return self.raw_send("save")

    def quit(self):
        res = self.raw_send("quit")
        self.close()
        return res

    def wait_ready(self, timeout=None):
        eff_timeout = max(timeout or DEFAULT_READY_TIMEOUT, DEFAULT_READY_TIMEOUT)
        start = time.time()
        opened_from_title = False
        last_state = None
        last_error = None
        while time.time() - start < eff_timeout:
            if self.proc is not None:
                rc = self.proc.poll()
                if rc is not None:
                    raise RuntimeError(
                        f"horizon-client exited ({rc}) during wait_ready (last_state={last_state}):\n"
                        f"{_tail_log(self.log_path)}"
                    )
            try:
                st = self.state()
                last_state = st
                last_error = None
                scr = st.get("screen")
                if scr == "playing" and st.get("player"):
                    return st
                if scr == "title" and not opened_from_title:
                    opened_from_title = True
                    self.created_worlds.add(self.world)
                    self.raw_send(f"open {self.world} 12345")
                elif scr == "paused":
                    self.raw_send("resume")
                elif scr == "dead":
                    self.raw_send("respawn")
            except Exception as exc:
                last_error = repr(exc)
            time.sleep(0.4)
        raise TimeoutError(
            f"World not ready within {eff_timeout}s (last_state={last_state}, last_error={last_error}):\n"
            f"{_tail_log(self.log_path)}"
        )


def launch_game(
    instance=None,
    world="rreturn_e2e_world",
    offscreen=True,
    socket_path=None,
    player_dir=None,
    audio=False,
    log_path=None,
    game_dir=None,
):
    eff_instance = instance or DEFAULT_INSTANCE
    eff_game_dir = (
        Path(game_dir)
        if game_dir is not None
        else (
            get_thread_game_dir()
            or (Path(os.environ["HORIZON_GAME_DIR"]) if os.environ.get("HORIZON_GAME_DIR") else None)
        )
    )
    client_bin = os.environ.get("HORIZON_CLIENT_BIN")
    resources_dir = os.environ.get("HORIZON_RESOURCES")
    if client_bin and resources_dir:
        horizon_home = os.environ.get("HORIZON_HOME") or str(default_saves_dir(eff_instance).parent)
        resolved_gd = os.environ.get("HORIZON_GAME_DIR") or (
            str(eff_game_dir) if eff_game_dir is not None else horizon_home
        )
        cmd = [
            client_bin,
            "--resources",
            resources_dir,
            "--game-dir",
            resolved_gd,
            "--home",
            horizon_home,
            "--world",
            world,
        ]
        if offscreen:
            cmd.append("--offscreen")
        if socket_path is not None:
            cmd += ["--control-socket", str(socket_path)]
        else:
            cmd += ["--control"]
        if player_dir is not None:
            cmd += ["--player-dir", str(player_dir)]
    else:
        cmd = [
            LAUNCHER_BIN,
            "play",
            "--instance",
            eff_instance,
        ]
        version = os.environ.get("HORIZON_VERSION")
        if version:
            cmd += ["--version", version]
        cmd += [
            "--world",
            world,
        ]
        if offscreen:
            cmd += ["--arg", "--offscreen"]
        if eff_game_dir is not None:
            eff_game_dir.mkdir(parents=True, exist_ok=True)
            cmd += [
                "--arg",
                "--game-dir",
                "--arg",
                str(eff_game_dir),
                "--arg",
                "--home",
                "--arg",
                str(eff_game_dir),
            ]
        if socket_path is not None:
            cmd += ["--arg", "--control-socket", "--arg", str(socket_path)]
        else:
            cmd += ["--arg", "--control"]
        if player_dir is not None:
            cmd += ["--arg", "--player-dir", "--arg", str(player_dir)]

    env = dict(os.environ)
    if audio:
        env.pop("HORIZON_NO_AUDIO", None)
        env["HORIZON_AUDIO"] = "1"
    else:
        env["HORIZON_NO_AUDIO"] = "1"
    env["HORIZON_TELEMETRY_URL"] = "off"
    env.setdefault("WGPU_BACKEND", "vulkan")
    env["RRETURN_DEV"] = "1"
    if socket_path is not None:
        env["HORIZON_CONTROL"] = str(socket_path)
    if log_path is not None:
        Path(log_path).parent.mkdir(parents=True, exist_ok=True)
        with open(log_path, "ab") as log_fh:
            proc = subprocess.Popen(cmd, env=env, stdout=log_fh, stderr=subprocess.STDOUT)
    else:
        proc = subprocess.Popen(cmd, env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    return proc