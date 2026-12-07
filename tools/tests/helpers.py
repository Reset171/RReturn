"""Shared E2E helper functions for scrubbing and UI tests."""

import json
import re
import tempfile
from pathlib import Path
from . import setup_clean_env as base_clean_env

SCRATCH_DIR = Path(tempfile.gettempdir()) / "rreturn_e2e_screenshots"

def _parse_res(res):
    if isinstance(res, dict):
        return res
    if isinstance(res, str):
        try:
            return json.loads(res)
        except Exception:
            start = res.find("{")
            if start != -1:
                return json.loads(res[start:])
    return {}

def _parse_pos(chat_str):
    nums = re.findall(r"[-+]?\d*\.?\d+(?:[eE][-+]?\d+)?", str(chat_str))
    if len(nums) >= 3:
        return [float(nums[0]), float(nums[1]), float(nums[2])]
    return None

def _setup_scrub(h):
    base_clean_env(h)
    h.rreturn("scrub on")

def _server_tick(h):
    st = _parse_res(h.rreturn("status --json"))
    assert isinstance(st.get("game_time"), int), f"Invalid status JSON: {st}"
    return st["game_time"]

def _scrub_seek_to_tick(h, target_tick):
    info = h.rreturn("scrub seek_ticks 0")
    m = re.search(r"to tick\s+(-?\d+(?:\.\d+)?)\s+\(", str(info))
    assert m is not None, f"Unexpected scrub seek output: {info}"
    curr_tick = float(m.group(1))
    delta = round(float(target_tick) - curr_tick)
    res = h.rreturn(f"scrub seek_ticks {delta}")
    assert re.search(r"to tick\s+(-?\d+(?:\.\d+)?)\s+\(", str(res)) is not None, (
        f"Failed scrub seek to {target_tick} (delta={delta}): {res}"
    )

def _query_gametime(h):
    st = _parse_res(h.rreturn("scrub status"))
    if st.get("enabled") and int(st.get("server_max_tick", 0)) > 0:
        return int(st["server_max_tick"])
    res = h.command("time query gametime")
    for line in res.get("chat", []):
        m = re.search(r"(?:the time is|время|time)\D+(\d+)", str(line), re.I)
        if m:
            return int(m.group(1))
    raise AssertionError(f"Failed to parse gametime from: {res} (scrub status={st})")

def _ui(h):
    st = h.rreturn("ui state")
    assert isinstance(st, dict), f"Expected JSON from 'rreturn ui state', got: {st}"
    return st

def _tick(h):
    st = h.rreturn("status --json")
    assert isinstance(st, dict) and isinstance(st.get("game_time"), int), f"Invalid status JSON: {st}"
    return st["game_time"]

def _ensure_creative_flight(h, keep_pos=None):
    for _ in range(3):
        if h.state().get("player", {}).get("flying"):
            return True
        h.raw_send("key space down")
        h.wait(1)
        h.raw_send("key space up")
        h.wait(1)
        h.raw_send("key space down")
        h.wait(1)
        h.raw_send("key space up")
        h.wait(1)
    if not h.state().get("player", {}).get("flying"):
        # At 10 ticks/frame on software Vulkan, wait(1) exceeds the 7-tick
        # double-tap window; spectator->creative in mid-air preserves flying=True
        # on Horizon's server abilities check once server position is above ground.
        if keep_pos is not None:
            h.tp(keep_pos[0], keep_pos[1], keep_pos[2])
            h.wait(3)
        h.command("gamemode spectator")
        for _ in range(15):
            st_sp = h.state()
            if st_sp.get("gamemode") == "spectator" and st_sp.get("player", {}).get("flying"):
                break
            h.wait(1)
        h.command("gamemode creative")
        for _ in range(15):
            st_f = h.state()
            if st_f.get("gamemode") == "creative" and st_f.get("player", {}).get("flying"):
                return True
            h.wait(1)
    return bool(h.state().get("player", {}).get("flying"))
