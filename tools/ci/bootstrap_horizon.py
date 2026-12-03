"""Bootstrap an isolated Horizon SDK, launcher, tools, and prepared 26.3 resources for CI."""

from __future__ import annotations

import argparse
from concurrent.futures import ThreadPoolExecutor
from collections import deque
import hashlib
import http.client
import json
import os
import shutil
import stat
import subprocess
import sys
import tarfile
import time
import tomllib
import urllib.error
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
DEFAULT_SDK_BASE = "https://horizon-mirror.nikitagrimm.de"
DEFAULT_HORIZON_SOURCE_TEMPLATE = "https://github.com/rdbtCVS/horizon/archive/{commit}.tar.gz"
DEFAULT_MIXINS_SOURCE_TEMPLATE = "https://github.com/arismoko/horizon-mixins/archive/{commit}.tar.gz"
DEFAULT_PISTON_PACKAGES = "https://piston-meta.mojang.com/v1/packages"
DEFAULT_RESOURCES_BASE = "https://resources.download.minecraft.net"
USER_AGENT = "rreturn-ci-bootstrap/1.0"


def read_manifest_pins(manifest_path: Path = ROOT / "horizon-mod.toml") -> dict[str, str]:
    manifest = tomllib.loads(manifest_path.read_text(encoding="utf-8"))
    native = manifest["native"]
    return {
        "game": str(native["game"]),
        "horizon": str(native["horizon"]),
        "mixins": str(native["mixins"]),
    }


def _http_get(url: str, timeout: int = 120, retries: int = 4) -> bytes:
    last_err: Exception | None = None
    for attempt in range(retries):
        req = urllib.request.Request(url, headers={"User-Agent": USER_AGENT})
        try:
            with urllib.request.urlopen(req, timeout=timeout) as resp:
                return resp.read()
        except (urllib.error.URLError, http.client.HTTPException, TimeoutError, OSError) as exc:
            last_err = exc
            if attempt + 1 < retries:
                time.sleep(min(2**attempt, 8))
    raise RuntimeError(f"Failed to download {url}: {last_err}")


def fetch_json(url: str) -> dict:
    return json.loads(_http_get(url).decode("utf-8"))


def _digest_file(path: Path, alg: str) -> str:
    h = hashlib.new(alg)
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def download_verified(url: str, dest: Path, expected_sha1: str | None = None, expected_sha256: str | None = None) -> Path:
    dest.parent.mkdir(parents=True, exist_ok=True)
    if dest.is_file():
        if expected_sha1 and _digest_file(dest, "sha1") == expected_sha1:
            return dest
        if expected_sha256 and _digest_file(dest, "sha256") == expected_sha256:
            return dest
        if not expected_sha1 and not expected_sha256:
            return dest
    tmp = dest.with_suffix(dest.suffix + ".part")
    data = _http_get(url)
    tmp.write_bytes(data)
    if expected_sha1:
        got = hashlib.sha1(data).hexdigest()
        if got != expected_sha1:
            tmp.unlink(missing_ok=True)
            raise RuntimeError(f"SHA-1 mismatch for {url}: expected {expected_sha1}, got {got}")
    if expected_sha256:
        got = hashlib.sha256(data).hexdigest()
        if got != expected_sha256:
            tmp.unlink(missing_ok=True)
            raise RuntimeError(f"SHA-256 mismatch for {url}: expected {expected_sha256}, got {got}")
    os.replace(tmp, dest)
    return dest


def extract_tarball_top_dir(archive: Path, dest_dir: Path) -> Path:
    marker = dest_dir / ".extracted.ok"
    if marker.is_file():
        return dest_dir
    if dest_dir.exists():
        shutil.rmtree(dest_dir)
    staging = dest_dir.with_suffix(".extracting")
    if staging.exists():
        shutil.rmtree(staging)
    staging.mkdir(parents=True, exist_ok=True)
    with tarfile.open(archive, "r:*") as tf:
        tf.extractall(staging, filter="data")
    entries = list(staging.iterdir())
    if len(entries) == 1 and entries[0].is_dir():
        os.replace(entries[0], dest_dir)
        shutil.rmtree(staging, ignore_errors=True)
    else:
        os.replace(staging, dest_dir)
    marker.write_text("ok\n", encoding="utf-8")
    return dest_dir


def extract_tar_xz(archive: Path, dest_dir: Path) -> Path:
    dest_dir.mkdir(parents=True, exist_ok=True)
    with tarfile.open(archive, "r:xz") as tf:
        tf.extractall(dest_dir, filter="data")
    return dest_dir


def apply_unified_patch(root: Path, patch_text: str) -> None:
    """Apply unified diff matching Horizon's narrow-reference-rule patcher."""
    lines = patch_text.splitlines()
    i = 0
    updates: list[tuple[Path, str]] = []
    while i < len(lines):
        line = lines[i]
        if not line.startswith("+++ b/"):
            i += 1
            continue
        rel = line[len("+++ b/") :]
        if not rel or rel.startswith("/") or ".." in Path(rel).parts:
            raise RuntimeError(f"Unsafe patch path: {rel}")
        target = root / rel
        old_lines = target.read_text(encoding="utf-8").splitlines()
        new_lines: list[str] = []
        at = 0
        i += 1
        while i < len(lines) and lines[i].startswith("@@ "):
            header = lines[i]
            start_str = header[len("@@ -") :].split(",")[0].split(" ")[0]
            start = max(0, int(start_str) - 1)
            if start < at:
                raise RuntimeError(f"Out-of-order hunk in {rel}: {header}")
            new_lines.extend(old_lines[at : min(start, len(old_lines))])
            at = start
            i += 1
            while i < len(lines):
                body = lines[i]
                if body.startswith("--- ") or body.startswith("+++ ") or body.startswith("@@ "):
                    break
                if body == "\\ No newline at end of file":
                    i += 1
                    continue
                if body and body[0] not in (" ", "-", "+"):
                    break
                mark = body[:1]
                rest = body[1:] if body else ""
                if mark == "+":
                    new_lines.append(rest)
                else:
                    if at >= len(old_lines) or old_lines[at] != rest:
                        got = old_lines[at] if at < len(old_lines) else "<EOF>"
                        raise RuntimeError(
                            f"Patch mismatch in {rel} at line {at + 1}: expected {rest!r}, got {got!r}"
                        )
                    at += 1
                    if mark != "-":
                        new_lines.append(rest)
                i += 1
        new_lines.extend(old_lines[at:])
        updates.append((target, "\n".join(new_lines) + "\n"))
    for path, content in updates:
        path.write_text(content, encoding="utf-8")


def _rule_matches_linux(rules: list[dict] | None) -> bool:
    if not rules:
        return True
    allowed = False
    for rule in rules:
        action = rule.get("action") == "allow"
        if rule.get("features"):
            continue
        os_info = rule.get("os")
        if os_info:
            name = os_info.get("name")
            if name and name != "linux":
                continue
            arch = os_info.get("arch")
            if arch and arch not in ("x86_64", "amd64", "x64"):
                continue
        allowed = action
    return allowed


def _is_required_asset(name: str) -> bool:
    if name == "pack.mcmeta" or name == "minecraft/sounds.json":
        return True
    if name.startswith("minecraft/sounds/"):
        return True
    if name.startswith("minecraft/textures/gui/title/background/panorama"):
        return True
    if name.startswith("minecraft/font/"):
        return True
    if name.startswith("minecraft/resourcepacks/"):
        return True
    if name.startswith("minecraft/lang/"):
        return True
    return False


def prepare_mojang_inputs(mojang_dir: Path, lock_data: dict) -> dict[str, Path]:
    mc = lock_data["minecraft"]
    version = str(mc["version"])
    manifest_sha1 = str(mc["manifest_sha1"])
    version_json_path = mojang_dir / "versions" / version / f"{version}.json"
    download_verified(
        f"{DEFAULT_PISTON_PACKAGES}/{manifest_sha1}/{version}.json",
        version_json_path,
        expected_sha1=manifest_sha1,
    )
    version_meta = json.loads(version_json_path.read_text(encoding="utf-8"))
    downloads = version_meta["downloads"]
    client_jar = mojang_dir / "versions" / version / f"{version}.jar"
    server_jar = mojang_dir / "versions" / version / f"server-{version}.jar"
    download_verified(downloads["client"]["url"], client_jar, expected_sha1=mc["client_sha1"])
    download_verified(downloads["server"]["url"], server_jar, expected_sha1=mc["server_sha1"])

    libraries_dir = mojang_dir / "libraries"
    lib_tasks: list[tuple[str, Path, str]] = []
    for lib in version_meta.get("libraries", []):
        if not _rule_matches_linux(lib.get("rules")):
            continue
        artifact = lib.get("downloads", {}).get("artifact")
        if not artifact:
            continue
        lib_tasks.append((artifact["url"], libraries_dir / artifact["path"], artifact["sha1"]))

    assets_dir = mojang_dir / "assets"
    asset_idx_info = version_meta["assetIndex"]
    asset_idx_id = str(asset_idx_info["id"])
    asset_idx_path = assets_dir / "indexes" / f"{asset_idx_id}.json"
    download_verified(asset_idx_info["url"], asset_idx_path, expected_sha1=asset_idx_info["sha1"])
    asset_idx = json.loads(asset_idx_path.read_text(encoding="utf-8"))
    obj_tasks: list[tuple[str, Path, str]] = []
    seen_hashes: set[str] = set()
    for asset_name, meta in asset_idx.get("objects", {}).items():
        if not _is_required_asset(asset_name):
            continue
        sha1 = str(meta["hash"])
        if sha1 in seen_hashes:
            continue
        seen_hashes.add(sha1)
        obj_path = assets_dir / "objects" / sha1[:2] / sha1
        obj_tasks.append((f"{DEFAULT_RESOURCES_BASE}/{sha1[:2]}/{sha1}", obj_path, sha1))

    all_tasks = lib_tasks + obj_tasks
    print(f"[bootstrap] Ensuring {len(lib_tasks)} libraries + {len(obj_tasks)} required assets...", flush=True)
    with ThreadPoolExecutor(max_workers=16) as pool:
        futures = [pool.submit(download_verified, url, path, sha1) for url, path, sha1 in all_tasks]
        for fut in futures:
            fut.result()

    return {
        "version_json": version_json_path,
        "client_jar": client_jar,
        "server_jar": server_jar,
        "libraries_dir": libraries_dir,
        "assets_dir": assets_dir,
    }


def _copy_exec(src: Path, dst: Path) -> Path:
    dst.parent.mkdir(parents=True, exist_ok=True)
    shutil.copy2(src, dst)
    mode = dst.stat().st_mode
    dst.chmod(mode | stat.S_IXUSR | stat.S_IXGRP | stat.S_IXOTH)
    return dst


def run_cmd(
    cmd: list[str],
    cwd: Path | None = None,
    env: dict[str, str] | None = None,
    *,
    capture_stdout: bool = False,
) -> str:
    print(f"[bootstrap] + {' '.join(cmd)}", flush=True)
    if capture_stdout:
        proc = subprocess.run(cmd, cwd=cwd, env=env, text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        if proc.stdout:
            sys.stdout.write(proc.stdout)
            sys.stdout.flush()
        if proc.stderr:
            sys.stderr.write(proc.stderr)
            sys.stderr.flush()
        if proc.returncode != 0:
            combined = "\n".join(part for part in (proc.stdout.strip(), proc.stderr.strip()) if part)
            raise subprocess.CalledProcessError(proc.returncode, cmd, output=combined)
        return proc.stdout
    proc = subprocess.Popen(
        cmd,
        cwd=cwd,
        env=env,
        text=True,
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        bufsize=1,
    )
    tail: deque[str] = deque(maxlen=40)
    assert proc.stdout is not None
    for line in proc.stdout:
        sys.stdout.write(line)
        sys.stdout.flush()
        tail.append(line)
    rc = proc.wait()
    if rc != 0:
        raise subprocess.CalledProcessError(rc, cmd, output="".join(tail))
    return ""


def bootstrap(args: argparse.Namespace) -> dict[str, str]:
    pins = read_manifest_pins()
    game_ver = pins["game"]
    horizon_commit = pins["horizon"]
    mixins_commit = pins["mixins"]
    sdk_base = args.sdk_base.rstrip("/")

    work_dir = Path(args.work_dir).resolve()
    data_home = Path(args.data_home).resolve()
    work_dir.mkdir(parents=True, exist_ok=True)
    data_home.mkdir(parents=True, exist_ok=True)

    sdk_meta = fetch_json(f"{sdk_base}/sdk-{horizon_commit}/sdk.json")
    build_info = sdk_meta["build"]
    nightly_date = str(build_info["date"])
    nightly_tag = f"nightly-{nightly_date}-{horizon_commit[:7]}"
    rust_toolchain = str(sdk_meta.get("toolchain", {}).get("rust", ""))
    print(f"[bootstrap] Target nightly tag={nightly_tag}, rust={rust_toolchain}, commit={horizon_commit}", flush=True)

    horizon_url = os.environ.get("HORIZON_SOURCE_URL") or DEFAULT_HORIZON_SOURCE_TEMPLATE.format(commit=horizon_commit)
    mixins_url = os.environ.get("HORIZON_MIXINS_SOURCE_URL") or DEFAULT_MIXINS_SOURCE_TEMPLATE.format(commit=mixins_commit)
    horizon_tgz = download_verified(horizon_url, work_dir / "downloads" / f"horizon-{horizon_commit}.tar.gz")
    mixins_tgz = download_verified(mixins_url, work_dir / "downloads" / f"horizon-mixins-{mixins_commit}.tar.gz")

    horizon_src = extract_tarball_top_dir(horizon_tgz, work_dir / "src" / f"horizon-{horizon_commit}")
    mixins_src = extract_tarball_top_dir(mixins_tgz, work_dir / "src" / f"horizon-mixins-{mixins_commit}")

    native_source_dir = data_home / "horizon-launcher" / "native" / "source" / horizon_commit
    if not (native_source_dir / ".horizon-revision").is_file():
        extract_tarball_top_dir(horizon_tgz, native_source_dir)
        (native_source_dir / ".extracted.ok").unlink(missing_ok=True)
        (native_source_dir / ".horizon-revision").write_text(horizon_commit, encoding="utf-8")

    patch_path = horizon_src / "tools" / "mixins" / "narrow-reference-rule.patch"
    patch_text = patch_path.read_text(encoding="utf-8")
    patch_hash = hashlib.sha256(patch_text.encode("utf-8")).hexdigest()

    mixins_bin_dir = (
        data_home
        / "horizon-launcher"
        / "native"
        / "tools"
        / mixins_commit[:12]
        / f"patched-{patch_hash[:12]}"
        / "bin"
    )
    mixins_bin = mixins_bin_dir / "horizon-mixins"
    if not mixins_bin.is_file():
        patched_marker = mixins_src / f".patched-{patch_hash[:12]}"
        if not patched_marker.is_file():
            apply_unified_patch(mixins_src, patch_text)
            patched_marker.write_text("ok\n", encoding="utf-8")
        run_cmd(["cargo", "build", "--release", "-p", "horizon-mixins-cli"], cwd=mixins_src)
        _copy_exec(mixins_src / "target" / "release" / "horizon-mixins", mixins_bin)

    nightly_dir = data_home / "horizon-launcher" / "versions" / nightly_tag
    nightly_dir.mkdir(parents=True, exist_ok=True)
    launcher_bin = work_dir / "bin" / "horizon-launcher"

    if not launcher_bin.is_file():
        run_cmd(["cargo", "build", "--release", "--locked", "--bin", "horizon-launcher"], cwd=horizon_src / "launcher")
        _copy_exec(horizon_src / "launcher" / "target" / "release" / "horizon-launcher", launcher_bin)

    needed_tools = ["horizon-prepare", "horizon-server", "horizon-ctl"]
    if any(not (nightly_dir / name).is_file() for name in needed_tools):
        run_cmd(
            [
                "cargo",
                "build",
                "--release",
                "--locked",
                "-p",
                "horizon-prepare",
                "--bin",
                "horizon-prepare",
                "-p",
                "horizon-server",
                "--bin",
                "horizon-server",
                "-p",
                "horizon-client-lib",
                "--bin",
                "horizon-ctl",
            ],
            cwd=horizon_src,
        )
        for name in needed_tools:
            _copy_exec(horizon_src / "target" / "release" / name, nightly_dir / name)

    wasm_std = nightly_dir / "horizon-wasm-std.wasm"
    if not wasm_std.is_file():
        run_cmd(
            [
                "cargo",
                "run",
                "--release",
                "--locked",
                "-p",
                "cargo-horizon-mod",
                "--",
                "wasm-std",
                str(wasm_std),
            ],
            cwd=horizon_src,
        )

    runtime_asset_name = "runtime-x86_64-unknown-linux-gnu.tar.xz"
    runtime_asset = sdk_meta["assets"][runtime_asset_name]
    runtime_txz = download_verified(
        f"{sdk_base}/sdk-{horizon_commit}/{runtime_asset_name}",
        work_dir / "downloads" / f"{horizon_commit}-{runtime_asset_name}",
        expected_sha256=runtime_asset["sha256"],
    )
    if not (nightly_dir / "horizon-client").is_file():
        runtime_unpacked = work_dir / "runtime" / horizon_commit[:12]
        if not (runtime_unpacked / "bin" / "horizon-client").is_file():
            extract_tar_xz(runtime_txz, runtime_unpacked)
        _copy_exec(runtime_unpacked / "bin" / "horizon-client", nightly_dir / "horizon-client")
        deps_dir = runtime_unpacked / "deps"
        if deps_dir.is_dir():
            for lib in deps_dir.glob("*.so*"):
                if lib.is_file():
                    _copy_exec(lib, nightly_dir / lib.name)

    shutil.copy2(horizon_src / "research-lock.json", nightly_dir / "research-lock.json")

    lock_data = json.loads((horizon_src / "research-lock.json").read_text(encoding="utf-8"))
    exporters_dir = nightly_dir / "exporters"
    resources_dir = nightly_dir / ".local" / "horizon-client" / game_ver
    check_proc = subprocess.run(
        [str(nightly_dir / "horizon-prepare"), "--check", "--root", str(horizon_src), "--output", str(resources_dir)],
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )
    need_resources = check_proc.returncode != 0
    need_exporters = not (exporters_dir / "manifest.json").is_file()
    imported_manifest = horizon_src / ".local" / "minecraft" / game_ver / "manifest.json"
    if need_resources or (need_exporters and not imported_manifest.is_file()):
        mojang = prepare_mojang_inputs(work_dir / "mojang", lock_data)
        run_cmd(
            [
                str(nightly_dir / "horizon-prepare"),
                "--prepare",
                "--complete",
                "--root",
                str(horizon_src),
                "--output",
                str(resources_dir),
                "--version-json",
                str(mojang["version_json"]),
                "--client-jar",
                str(mojang["client_jar"]),
                "--server-jar",
                str(mojang["server_jar"]),
                "--libraries-dir",
                str(mojang["libraries_dir"]),
                "--assets-dir",
                str(mojang["assets_dir"]),
            ]
        )

    if need_exporters:
        exp_out = run_cmd(
            [str(nightly_dir / "horizon-prepare"), "compile-exporters", "--root", str(horizon_src)],
            capture_stdout=True,
        )
        compiled_dir = Path(exp_out.strip().splitlines()[-1].strip())
        if exporters_dir.exists():
            shutil.rmtree(exporters_dir)
        shutil.copytree(compiled_dir, exporters_dir)

    (nightly_dir / ".installed").write_text("", encoding="utf-8")

    sdk_versions_file = data_home / "horizon-launcher" / "native" / "sdk" / "versions" / nightly_tag
    sdk_versions_file.parent.mkdir(parents=True, exist_ok=True)
    sdk_versions_file.write_text(horizon_commit, encoding="utf-8")

    instance_name = args.instance
    instance_home = data_home / "horizon" / "instances" / instance_name
    instance_home.mkdir(parents=True, exist_ok=True)

    launcher_home = data_home / "horizon-launcher"
    launcher_home.mkdir(parents=True, exist_ok=True)
    (launcher_home / "instances.json").write_text(
        json.dumps(
            {
                "instances": {
                    instance_name: {
                        "name": "CI",
                        "version": nightly_tag,
                        "channel": "nightly",
                    }
                }
            },
            indent=2,
        ),
        encoding="utf-8",
    )
    (launcher_home / "settings.json").write_text(
        json.dumps(
            {
                "selected": nightly_tag,
                "following": nightly_tag,
                "instance_versions_migrated": True,
                "game_architecture": "auto",
                "instance": instance_name,
                "native_mods_allowed_at": int(time.time()),
                "language": "en",
            },
            indent=2,
        ),
        encoding="utf-8",
    )

    info = {
        "game_version": game_ver,
        "horizon_commit": horizon_commit,
        "mixins_commit": mixins_commit,
        "nightly_tag": nightly_tag,
        "rust_toolchain": rust_toolchain,
        "instance": instance_name,
        "horizon_home": str(instance_home),
        "launcher_bin": str(launcher_bin),
        "launcher_bin_dir": str(launcher_bin.parent),
        "resources_dir": str(resources_dir),
        "data_home": str(data_home),
        "sdk_base": sdk_base,
    }
    print(json.dumps(info, indent=2), flush=True)
    return info


def _emit_gh_error(title: str, detail: str) -> None:
    escaped = detail.replace("%", "%25").replace("\r", "%0D").replace("\n", "%0A")
    print(f"::error title={title}::{escaped}", file=sys.stderr, flush=True)


def main() -> None:
    parser = argparse.ArgumentParser(description="Bootstrap Horizon tools and resources for RReturn CI")
    parser.add_argument("--work-dir", type=Path, required=True)
    parser.add_argument(
        "--data-home",
        type=Path,
        default=Path(os.environ.get("XDG_DATA_HOME", Path.home() / ".local/share")),
    )
    parser.add_argument("--sdk-base", type=str, default=os.environ.get("HORIZON_SDK_BASE") or DEFAULT_SDK_BASE)
    parser.add_argument("--instance", type=str, default="ci")
    args = parser.parse_args()
    try:
        bootstrap(args)
    except subprocess.CalledProcessError as exc:
        tail = "\n".join((exc.output or "").splitlines()[-25:])
        _emit_gh_error("Bootstrap command failed", f"exit={exc.returncode} cmd={' '.join(map(str, exc.cmd))}\n{tail}")
        raise SystemExit(exc.returncode or 1)
    except Exception as exc:
        _emit_gh_error("Bootstrap failed", str(exc))
        raise SystemExit(1)


if __name__ == "__main__":
    main()
