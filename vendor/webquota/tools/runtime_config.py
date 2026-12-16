"""Single-source-of-truth runtime configuration & auto-discovery for the web-quota stack.

Zero third-party dependencies (Python 3.10+ stdlib only).
Zero hardcoded usernames, drive letters, or machine-specific paths.

Resolution priority:
  1. Explicit overrides (function kwargs / CLI flags)
  2. Environment variables (`WEBQUOTA_*`)
  3. JSON config file (`WEBQUOTA_CONFIG` or `<root>/stack-config.json`)
  4. Zero-config auto-discovery relative to `<root>`
"""
from __future__ import annotations

import ctypes
import importlib.util
import json
import os
import secrets
import shutil
import socket
import sys
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any, Callable
from urllib.parse import urlparse

DEFAULT_GATEWAY_HOST = "127.0.0.1"
DEFAULT_GATEWAY_PORT = 8083
DEFAULT_RELAY_HOST = "127.0.0.1"
DEFAULT_RELAY_PORT = 8084
DEFAULT_CONTEXT_LENGTH = 1000000
DEFAULT_MAX_INLINE_PROMPT_BYTES = 3800000
DEFAULT_PROXY_FALLBACK = "http://127.0.0.1:7897"
DEFAULT_PROXY_CANDIDATES = (
    "http://127.0.0.1:7897",
    "http://127.0.0.1:7890",
    "http://127.0.0.1:10809",
    "http://127.0.0.1:10808",
)
LEGACY_DEFAULT_MUTEX = "Local\\AgyLabWebQuotaWatchdogMutex_v1"


def default_root() -> Path:
    env_root = os.environ.get("WEBQUOTA_ROOT", "").strip()
    if env_root:
        return Path(os.path.expandvars(env_root)).expanduser().resolve()
    return Path(__file__).resolve().parents[1]


def expand_path(raw: str | Path, root: Path) -> Path:
    text = str(raw).strip()
    expanded = os.path.expanduser(os.path.expandvars(text))
    path = Path(expanded)
    if not path.is_absolute():
        path = root / path
    return path.resolve()


def _parse_bool(value: Any, default: bool) -> bool:
    if isinstance(value, bool):
        return value
    if value is None:
        return default
    low = str(value).strip().lower()
    if low in ("1", "true", "yes", "on"):
        return True
    if low in ("0", "false", "no", "off"):
        return False
    return default


def _parse_int(value: Any, default: int) -> int:
    if value is None or value == "":
        return default
    try:
        return int(value)
    except (TypeError, ValueError):
        return default


def _parse_float(value: Any, default: float) -> float:
    if value is None or value == "":
        return default
    try:
        return float(value)
    except (TypeError, ValueError):
        return default


def tcp_probe(host: str, port: int, timeout: float = 0.25) -> bool:
    if not host or port <= 0:
        return False
    try:
        with socket.create_connection((host, port), timeout=timeout):
            return True
    except OSError:
        return False


def parse_proxy_url(url: str) -> tuple[str, int]:
    cleaned = url.strip()
    if not cleaned:
        return "", 0
    if "://" not in cleaned:
        cleaned = f"http://{cleaned}"
    parsed = urlparse(cleaned)
    host = parsed.hostname or ""
    if parsed.port is not None:
        port = parsed.port
    elif parsed.scheme in ("socks5", "socks5h", "socks4"):
        port = 1080
    elif parsed.scheme == "https":
        port = 443
    else:
        port = 80
    return host, port


def resolve_proxy(
    raw_url: str,
    candidates: tuple[str, ...] = DEFAULT_PROXY_CANDIDATES,
    fallback: str = DEFAULT_PROXY_FALLBACK,
    *,
    probe: bool = True,
    tcp_probe_fn: Callable[[str, int, float], bool] = tcp_probe,
) -> tuple[bool, str, str, int]:
    spec = (raw_url or "auto").strip()
    low = spec.lower()
    if low in ("none", "direct", "disabled", "off"):
        return False, "", "", 0
    if low != "auto":
        url = spec if "://" in spec else f"http://{spec}"
        host, port = parse_proxy_url(url)
        return True, url, host, port

    if probe:
        for cand in candidates:
            host, port = parse_proxy_url(cand)
            if host and port > 0 and tcp_probe_fn(host, port, 0.25):
                url = cand if "://" in cand else f"http://{cand}"
                return True, url, host, port

    fb = (fallback or DEFAULT_PROXY_FALLBACK).strip()
    if fb.lower() in ("none", "direct", ""):
        return False, "", "", 0
    url = fb if "://" in fb else f"http://{fb}"
    host, port = parse_proxy_url(url)
    return True, url, host, port


def resolve_python_executables(
    root: Path,
    configured_exe: str = "auto",
    configured_windowless: str = "auto",
) -> tuple[Path, Path]:
    """Return `(console_python, windowless_python)` with zero hardcoded user paths."""
    bundled_dir = root / "runtime" / "python"
    bundled_py = bundled_dir / "python.exe"
    bundled_pyw = bundled_dir / "pythonw.exe"

    # 1. Resolve console python
    if configured_exe and configured_exe.strip().lower() != "auto":
        py_exe = expand_path(configured_exe, root)
    elif bundled_py.is_file():
        py_exe = bundled_py.resolve()
    else:
        curr = Path(sys.executable).resolve()
        if curr.name.lower() == "pythonw.exe" and (curr.parent / "python.exe").is_file():
            py_exe = (curr.parent / "python.exe").resolve()
        elif curr.is_file():
            py_exe = curr
        else:
            found = shutil.which("python") or shutil.which("python3")
            py_exe = Path(found).resolve() if found else curr

    # 2. Resolve windowless python (pythonw.exe on Windows)
    if configured_windowless and configured_windowless.strip().lower() != "auto":
        pyw_exe = expand_path(configured_windowless, root)
    elif bundled_pyw.is_file():
        pyw_exe = bundled_pyw.resolve()
    elif bundled_py.is_file():
        pyw_exe = bundled_py.resolve()
    else:
        sibling_pyw = py_exe.parent / "pythonw.exe"
        if sibling_pyw.is_file():
            pyw_exe = sibling_pyw.resolve()
        else:
            found_pyw = shutil.which("pythonw")
            pyw_exe = Path(found_pyw).resolve() if found_pyw else py_exe

    return py_exe, pyw_exe


def discover_lab_exe(root: Path, configured: str = "auto") -> Path | None:
    spec = (configured or "auto").strip()
    if spec.lower() in ("none", "disabled", "off", ""):
        return None
    if spec.lower() != "auto":
        p = expand_path(spec, root)
        return p if p.is_file() else p

    candidates = (
        root / "app" / "Antigravity Lab" / "Antigravity Lab.exe",
        root / "Antigravity Lab" / "Antigravity Lab.exe",
        root.parent / "agy-lab" / "app" / "Antigravity Lab" / "Antigravity Lab.exe",
    )
    for cand in candidates:
        if cand.is_file():
            return cand.resolve()
    return None


def resolve_lab_appdata(root: Path, configured: str = "auto") -> Path:
    spec = (configured or "auto").strip()
    if spec.lower() != "auto" and spec:
        return expand_path(spec, root)
    appdata = os.environ.get("APPDATA", "").strip()
    if appdata:
        return (Path(appdata) / "AGY Lab").resolve()
    return (Path.home() / "AppData" / "Roaming" / "AGY Lab").resolve()


def resolve_orig_gemini_dir(root: Path, configured: str = "auto") -> Path:
    spec = (configured or "auto").strip()
    if spec.lower() != "auto" and spec:
        return expand_path(spec, root)
    return (Path.home() / ".gemini").resolve()


def default_mutex_name(relay_port: int, configured: str = "") -> str:
    cleaned = (configured or "").strip()
    if cleaned:
        return cleaned
    if relay_port == DEFAULT_RELAY_PORT:
        return LEGACY_DEFAULT_MUTEX
    return f"Local\\WebQuotaWatchdogMutex_{relay_port}"


def _kernel32():
    k32 = ctypes.WinDLL("kernel32", use_last_error=True)
    k32.CreateMutexW.argtypes = [ctypes.c_void_p, ctypes.c_bool, ctypes.c_wchar_p]
    k32.CreateMutexW.restype = ctypes.c_void_p
    k32.WaitForSingleObject.argtypes = [ctypes.c_void_p, ctypes.c_uint32]
    k32.WaitForSingleObject.restype = ctypes.c_uint32
    k32.ReleaseMutex.argtypes = [ctypes.c_void_p]
    k32.ReleaseMutex.restype = ctypes.c_bool
    k32.CloseHandle.argtypes = [ctypes.c_void_p]
    k32.CloseHandle.restype = ctypes.c_bool
    return k32


def is_mutex_held(mutex_name: str) -> bool:
    """Non-blocking sub-millisecond check whether a Windows Named Mutex is already held."""
    if sys.platform != "win32" or not mutex_name:
        return False
    kernel32 = _kernel32()
    ctypes.set_last_error(0)
    handle = kernel32.CreateMutexW(None, False, mutex_name)
    if not handle:
        return False
    err = ctypes.get_last_error()
    kernel32.CloseHandle(handle)
    return err == 183  # ERROR_ALREADY_EXISTS


def acquire_lock_mutex(mutex_name: str, wait_ms: int = 35000):
    """Acquire ownership of a cross-process Windows Named Mutex, waiting up to wait_ms."""
    if sys.platform != "win32" or not mutex_name:
        return object()
    kernel32 = _kernel32()
    ctypes.set_last_error(0)
    handle = kernel32.CreateMutexW(None, False, mutex_name)
    if not handle:
        return None
    wait_res = kernel32.WaitForSingleObject(handle, max(0, int(wait_ms)))
    if wait_res in (0x00000000, 0x00000080):  # WAIT_OBJECT_0 or WAIT_ABANDONED
        return handle
    kernel32.CloseHandle(handle)
    return None


def release_lock_mutex(handle) -> None:
    """Release ownership and close a Windows Named Mutex obtained via acquire_lock_mutex."""
    if sys.platform != "win32" or not handle:
        return
    try:
        kernel32 = _kernel32()
        kernel32.ReleaseMutex(handle)
        kernel32.CloseHandle(handle)
    except Exception:
        pass


def ensure_secrets(root: Path) -> dict[str, Any]:
    """Idempotently bootstrap missing secret files without ever overwriting or returning values."""
    root = Path(root).resolve()
    root.mkdir(parents=True, exist_ok=True)
    created: list[str] = []

    api_key_path = root / "api-key.txt"
    if not api_key_path.is_file() or not api_key_path.read_text(encoding="utf-8", errors="ignore").strip():
        api_key_path.write_text(f"sk-wq-{secrets.token_urlsafe(32)}\n", encoding="utf-8")
        created.append("api-key.txt")

    admin_token_path = root / "admin-token.txt"
    if not admin_token_path.is_file() or not admin_token_path.read_text(encoding="utf-8", errors="ignore").strip():
        admin_token_path.write_text(f"{secrets.token_hex(16)}\n", encoding="utf-8")
        created.append("admin-token.txt")

    return {
        "ok": True,
        "root": str(root),
        "api_key_ready": api_key_path.is_file(),
        "admin_token_ready": admin_token_path.is_file(),
        "created": created,
    }


def load_sibling_module(filename: str, mod_name: str, tools_dir: Path | None = None):
    """Safely load a sibling .py script even when imported via importlib or hyphenated names."""
    if mod_name in sys.modules:
        return sys.modules[mod_name]
    base = Path(tools_dir).resolve() if tools_dir is not None else Path(__file__).resolve().parent
    spec = importlib.util.spec_from_file_location(mod_name, base / filename)
    if spec is None or spec.loader is None:
        raise ImportError(f"Cannot load {filename} from {base}")
    mod = importlib.util.module_from_spec(spec)
    sys.modules[mod_name] = mod
    spec.loader.exec_module(mod)
    return mod


@dataclass
class GatewaySettings:
    host: str = DEFAULT_GATEWAY_HOST
    port: int = DEFAULT_GATEWAY_PORT
    exe: Path = field(default_factory=lambda: default_root() / "gemini-web2api-go.exe")
    db_path: Path = field(default_factory=lambda: default_root() / "data" / "gemini.db")
    extra_args: tuple[str, ...] = ()

    @property
    def base_url(self) -> str:
        return f"http://{self.host}:{self.port}"


@dataclass
class RelaySettings:
    host: str = DEFAULT_RELAY_HOST
    port: int = DEFAULT_RELAY_PORT
    context_length: int = DEFAULT_CONTEXT_LENGTH
    max_inline_prompt_bytes: int = DEFAULT_MAX_INLINE_PROMPT_BYTES

    @property
    def base_url(self) -> str:
        return f"http://{self.host}:{self.port}"

    @property
    def openai_base_url(self) -> str:
        return f"{self.base_url}/v1"

    @property
    def mcp_url(self) -> str:
        return f"{self.base_url}/mcp"

    @property
    def health_url(self) -> str:
        return f"{self.base_url}/_relay/health"


@dataclass
class ProxySettings:
    enabled: bool = True
    url: str = DEFAULT_PROXY_FALLBACK
    host: str = "127.0.0.1"
    port: int = 7897


@dataclass
class PythonSettings:
    executable: Path = field(default_factory=lambda: Path(sys.executable))
    windowless: Path = field(default_factory=lambda: Path(sys.executable))


@dataclass
class WatchdogSettings:
    enabled: bool = True
    interval_sec: float = 10.0
    restart_cooldown_sec: float = 15.0
    proxy_reset_debounce_sec: float = 20.0
    mutex_name: str = LEGACY_DEFAULT_MUTEX


@dataclass
class LabSettings:
    enabled: bool = True
    exe: Path | None = None
    appdata_dir: Path = field(default_factory=lambda: Path.home() / "AppData" / "Roaming" / "AGY Lab")
    orig_gemini_dir: Path = field(default_factory=lambda: Path.home() / ".gemini")
    extra_args: tuple[str, ...] = ("--remote-debugging-port=0",)
    open_admin_panel_when_no_accounts: bool = True


@dataclass
class StackConfig:
    root: Path
    config_path: Path | None
    gateway: GatewaySettings
    relay: RelaySettings
    proxy: ProxySettings
    python: PythonSettings
    watchdog: WatchdogSettings
    lab: LabSettings

    def to_public_dict(self) -> dict[str, Any]:
        return {
            "root": str(self.root),
            "config_path": str(self.config_path) if self.config_path else None,
            "gateway": {
                "host": self.gateway.host,
                "port": self.gateway.port,
                "base_url": self.gateway.base_url,
                "exe": str(self.gateway.exe),
                "exe_exists": self.gateway.exe.is_file(),
                "db_path": str(self.gateway.db_path),
                "extra_args": list(self.gateway.extra_args),
            },
            "relay": {
                "host": self.relay.host,
                "port": self.relay.port,
                "base_url": self.relay.base_url,
                "openai_base_url": self.relay.openai_base_url,
                "mcp_url": self.relay.mcp_url,
                "health_url": self.relay.health_url,
                "context_length": self.relay.context_length,
                "max_inline_prompt_bytes": self.relay.max_inline_prompt_bytes,
            },
            "proxy": {
                "enabled": self.proxy.enabled,
                "url": self.proxy.url,
                "host": self.proxy.host,
                "port": self.proxy.port,
            },
            "python": {
                "executable": str(self.python.executable),
                "windowless": str(self.python.windowless),
            },
            "watchdog": {
                "enabled": self.watchdog.enabled,
                "interval_sec": self.watchdog.interval_sec,
                "restart_cooldown_sec": self.watchdog.restart_cooldown_sec,
                "proxy_reset_debounce_sec": self.watchdog.proxy_reset_debounce_sec,
                "mutex_name": self.watchdog.mutex_name,
            },
            "lab": {
                "enabled": self.lab.enabled,
                "exe": str(self.lab.exe) if self.lab.exe else None,
                "exe_exists": bool(self.lab.exe and self.lab.exe.is_file()),
                "appdata_dir": str(self.lab.appdata_dir),
                "orig_gemini_dir": str(self.lab.orig_gemini_dir),
                "extra_args": list(self.lab.extra_args),
                "open_admin_panel_when_no_accounts": self.lab.open_admin_panel_when_no_accounts,
            },
        }


def load_stack_config(
    *,
    root: str | Path | None = None,
    config_path: str | Path | None = None,
    env: dict[str, str] | None = None,
    probe_proxy: bool = True,
    tcp_probe_fn: Callable[[str, int, float], bool] = tcp_probe,
) -> StackConfig:
    environ = os.environ if env is None else env

    if root is not None:
        resolved_root = Path(os.path.expanduser(os.path.expandvars(str(root)))).resolve()
    elif environ.get("WEBQUOTA_ROOT", "").strip():
        resolved_root = Path(os.path.expanduser(os.path.expandvars(environ["WEBQUOTA_ROOT"].strip()))).resolve()
    else:
        resolved_root = Path(__file__).resolve().parents[1]

    cfg_file: Path | None = None
    if config_path is not None:
        cfg_file = expand_path(config_path, resolved_root)
    elif environ.get("WEBQUOTA_CONFIG", "").strip():
        cfg_file = expand_path(environ["WEBQUOTA_CONFIG"].strip(), resolved_root)
    else:
        candidate = resolved_root / "stack-config.json"
        if candidate.is_file():
            cfg_file = candidate.resolve()

    raw: dict[str, Any] = {}
    if cfg_file is not None and cfg_file.is_file():
        loaded = json.loads(cfg_file.read_text(encoding="utf-8"))
        if isinstance(loaded, dict):
            raw = loaded

    gw_raw = raw.get("gateway") if isinstance(raw.get("gateway"), dict) else {}
    rl_raw = raw.get("relay") if isinstance(raw.get("relay"), dict) else {}
    px_raw = raw.get("proxy") if isinstance(raw.get("proxy"), dict) else {}
    py_raw = raw.get("python") if isinstance(raw.get("python"), dict) else {}
    wd_raw = raw.get("watchdog") if isinstance(raw.get("watchdog"), dict) else {}
    lb_raw = raw.get("lab") if isinstance(raw.get("lab"), dict) else {}

    # Gateway
    gw_host = (environ.get("WEBQUOTA_GATEWAY_HOST") or gw_raw.get("host") or DEFAULT_GATEWAY_HOST).strip()
    gw_port = _parse_int(environ.get("WEBQUOTA_GATEWAY_PORT") or gw_raw.get("port"), DEFAULT_GATEWAY_PORT)
    gw_exe_spec = environ.get("WEBQUOTA_GATEWAY_EXE") or gw_raw.get("exe") or "gemini-web2api-go.exe"
    gw_db_spec = environ.get("WEBQUOTA_DB_PATH") or gw_raw.get("db_path") or "data/gemini.db"
    gw_extra = tuple(str(x) for x in (gw_raw.get("extra_args") or ()) if str(x))
    gateway = GatewaySettings(
        host=gw_host,
        port=gw_port,
        exe=expand_path(gw_exe_spec, resolved_root),
        db_path=expand_path(gw_db_spec, resolved_root),
        extra_args=gw_extra,
    )

    # Relay
    rl_host = (environ.get("WEBQUOTA_RELAY_HOST") or rl_raw.get("host") or DEFAULT_RELAY_HOST).strip()
    rl_port = _parse_int(environ.get("WEBQUOTA_RELAY_PORT") or rl_raw.get("port"), DEFAULT_RELAY_PORT)
    ctx_len = _parse_int(environ.get("WEBQUOTA_CONTEXT_LENGTH") or rl_raw.get("context_length"), DEFAULT_CONTEXT_LENGTH)
    max_inline = _parse_int(
        environ.get("WEBQUOTA_MAX_INLINE_PROMPT_BYTES") or rl_raw.get("max_inline_prompt_bytes"),
        DEFAULT_MAX_INLINE_PROMPT_BYTES,
    )
    relay = RelaySettings(
        host=rl_host,
        port=rl_port,
        context_length=ctx_len,
        max_inline_prompt_bytes=max_inline,
    )

    # Proxy
    px_spec = (environ.get("WEBQUOTA_PROXY_URL") or px_raw.get("url") or "auto").strip()
    raw_cands = px_raw.get("candidates")
    candidates = tuple(str(c) for c in raw_cands) if isinstance(raw_cands, list) and raw_cands else DEFAULT_PROXY_CANDIDATES
    fallback = str(px_raw.get("fallback") or DEFAULT_PROXY_FALLBACK)
    px_enabled, px_url, px_host, px_port = resolve_proxy(
        px_spec,
        candidates=candidates,
        fallback=fallback,
        probe=probe_proxy,
        tcp_probe_fn=tcp_probe_fn,
    )
    proxy = ProxySettings(enabled=px_enabled, url=px_url, host=px_host, port=px_port)

    # Python
    py_exe_spec = (environ.get("WEBQUOTA_PYTHON") or py_raw.get("executable") or "auto").strip()
    pyw_spec = (environ.get("WEBQUOTA_PYTHONW") or py_raw.get("windowless") or "auto").strip()
    py_exe, pyw_exe = resolve_python_executables(resolved_root, py_exe_spec, pyw_spec)
    python_cfg = PythonSettings(executable=py_exe, windowless=pyw_exe)

    # Watchdog
    wd_enabled = _parse_bool(environ.get("WEBQUOTA_WATCHDOG_ENABLED"), _parse_bool(wd_raw.get("enabled"), True))
    wd_mutex_raw = (environ.get("WEBQUOTA_WATCHDOG_MUTEX") or wd_raw.get("mutex_name") or "").strip()
    watchdog = WatchdogSettings(
        enabled=wd_enabled,
        interval_sec=_parse_float(wd_raw.get("interval_sec"), 10.0),
        restart_cooldown_sec=_parse_float(wd_raw.get("restart_cooldown_sec"), 15.0),
        proxy_reset_debounce_sec=_parse_float(wd_raw.get("proxy_reset_debounce_sec"), 20.0),
        mutex_name=default_mutex_name(relay.port, wd_mutex_raw),
    )

    # Lab (optional desktop UI layer)
    lab_enabled = _parse_bool(environ.get("WEBQUOTA_LAB_ENABLED"), _parse_bool(lb_raw.get("enabled"), True))
    lab_exe_spec = (environ.get("WEBQUOTA_LAB_EXE") or lb_raw.get("exe") or "auto").strip()
    lab_appdata_spec = (environ.get("WEBQUOTA_LAB_APPDATA") or lb_raw.get("appdata_dir") or "auto").strip()
    orig_gem_spec = (environ.get("WEBQUOTA_ORIG_GEMINI") or lb_raw.get("orig_gemini_dir") or "auto").strip()
    lab_extra = tuple(str(x) for x in (lb_raw.get("extra_args") if isinstance(lb_raw.get("extra_args"), list) else ["--remote-debugging-port=0"]))
    lab = LabSettings(
        enabled=lab_enabled,
        exe=discover_lab_exe(resolved_root, lab_exe_spec),
        appdata_dir=resolve_lab_appdata(resolved_root, lab_appdata_spec),
        orig_gemini_dir=resolve_orig_gemini_dir(resolved_root, orig_gem_spec),
        extra_args=lab_extra,
        open_admin_panel_when_no_accounts=_parse_bool(lb_raw.get("open_admin_panel_when_no_accounts"), True),
    )

    return StackConfig(
        root=resolved_root,
        config_path=cfg_file,
        gateway=gateway,
        relay=relay,
        proxy=proxy,
        python=python_cfg,
        watchdog=watchdog,
        lab=lab,
    )
