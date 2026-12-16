"""Local OpenAI & MCP relay for the decoupled Gemini Web2API stack.

Adds the local API key before forwarding to the upstream gateway, handles
transient 502 / proxy-cooldown auto-recovery, normalizes tool schemas and
context budgets, and exposes a local liveness endpoint (`GET /_relay/health`).
Zero third-party dependencies.
"""
import argparse
import copy
import http.client
import importlib.util
import json
import socket
import sys
import threading
import time
import urllib.error
import urllib.request
from dataclasses import dataclass
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from typing import Callable


def _load_runtime_config_module():
    mod_name = "runtime_config"
    if mod_name in sys.modules:
        return sys.modules[mod_name]
    cfg_path = Path(__file__).resolve().parent / "runtime_config.py"
    if not cfg_path.is_file():
        return None
    spec = importlib.util.spec_from_file_location(mod_name, cfg_path)
    if spec is None or spec.loader is None:
        return None
    mod = importlib.util.module_from_spec(spec)
    sys.modules[mod_name] = mod
    spec.loader.exec_module(mod)
    return mod


UPSTREAM = "http://127.0.0.1:8083"
_LOOPBACK_OPENER = urllib.request.build_opener(urllib.request.ProxyHandler({}))


def loopback_urlopen(req, timeout=None):
    return _LOOPBACK_OPENER.open(req, timeout=timeout)


HOP_BY_HOP = {
    "connection",
    "keep-alive",
    "proxy-authenticate",
    "proxy-authorization",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
    "host",
    "content-length",
    "authorization",
    "x-api-key",
    "x-goog-api-key",
    "accept-encoding",
}


def resolve_secret_path(filename: str, base_dir: Path | None = None) -> Path:
    base = Path(base_dir).resolve() if base_dir is not None else Path(__file__).resolve().parent
    for candidate in (base / filename, base.parent / filename):
        if candidate.is_file():
            return candidate.resolve()
    raise FileNotFoundError(f"Secret file not found in {base} or {base.parent}: {filename}")


def load_secret_text(filename: str, base_dir: Path | None = None) -> str:
    return resolve_secret_path(filename, base_dir=base_dir).read_text(encoding="utf-8").strip()


@dataclass
class RelayConfig:
    upstream: str = UPSTREAM
    api_key: str = ""
    admin_token: str = ""
    proxy_host: str = "127.0.0.1"
    proxy_port: int = 7897
    proxy_enabled: bool = True
    probe_timeout_sec: float = 1.0
    reset_debounce_sec: float = 3.0
    upstream_timeout_sec: float = 600.0
    admin_timeout_sec: float = 5.0
    transient_retry_delay_sec: float = 1.5
    context_length: int = 1000000
    max_inline_prompt_bytes: int = 3800000
    max_attachments: int = 9


def probe_tcp_alive(host: str, port: int, timeout: float = 1.0) -> bool:
    try:
        with socket.create_connection((host, port), timeout=timeout):
            return True
    except OSError:
        return False


CHAT_MEDIA_EXCLUDE_KEYWORDS = (
    "image",
    "imagen",
    "veo",
    "video",
    "music",
    "lyria",
    "tts",
    "audio",
    "embed",
)


def is_proxy_unavailable_error(status: int, body: bytes) -> bool:
    if status != 502:
        return False
    low = body.lower()
    return (
        b"proxy_unavailable" in low
        or b"proxyconnect tcp" in low
        or (b"connectex" in low and (b"127.0.0.1:" in low or b"actively refused" in low or "积极拒绝".encode("utf-8") in body))
    )


def is_transient_502_error(status: int, body: bytes) -> bool:
    if status != 502:
        return False
    low = body.lower()
    return (
        b"no content frame" in low
        or b"unexpected eof" in low
        or b": eof" in low
        or b"tls handshake timeout" in low
        or b"connection reset by peer" in low
        or b"broken pipe" in low
        or b"wsarecv" in low
        or b"wsasend" in low
        or b"forcibly closed" in low
        or b"stream error" in low
        or b"rst_stream" in low
        or b"inner[31]" in low
        or "远程主机强迫关闭".encode("utf-8") in body
        or "中止了一个已建立的连接".encode("utf-8") in body
    )


def is_retryable_sse_error(error_obj: object) -> bool:
    """Return True when an in-stream SSE error is a transient empty-frame / upstream hiccup."""
    if not isinstance(error_obj, dict):
        return False
    msg = str(error_obj.get("message") or "").lower()
    err_type = str(error_obj.get("type") or "").lower()
    if any(
        needle in msg
        for needle in (
            "no content frame",
            "inner[31]",
            "failure reply",
            "unexpected eof",
            "connection reset",
        )
    ):
        return True
    return err_type == "upstream_error" and "empty" in msg


_FENCE_NUDGE_TEXT = (
    "[System reminder: Do NOT invoke any native/internal default_api function call — "
    "the web backend silently drops native function calls and returns an empty response. "
    "To call any tool, output visible text with a fenced block:\n"
    "```tool_call\n{\"name\": \"tool_name\", \"arguments\": {...}}\n```\n"
    "Otherwise reply directly in visible plain text.]"
)
_PLAIN_TEXT_ESCAPE_TEXT = (
    "[System reminder: Tool calls are disabled for this recovery turn. "
    "Reply directly to the user in clear visible plain text (if you need clarification, ask directly in plain text).]"
)


def _append_trailing_reminder(messages: list, reminder: str) -> list:
    cloned = copy.deepcopy(messages)
    if cloned and isinstance(cloned[-1], dict) and cloned[-1].get("role") == "user":
        last = cloned[-1]
        content = last.get("content")
        if isinstance(content, str):
            last["content"] = f"{content}\n\n{reminder}"
            return cloned
        if isinstance(content, list):
            content.append({"type": "text", "text": f"\n\n{reminder}"})
            return cloned
    cloned.append({"role": "user", "content": reminder})
    return cloned


def build_nonstream_fallback_body(body: bytes | None, *, mode: str = "fence_nudge") -> bytes | None:
    """Clone a streaming /v1/chat/completions JSON body with stream=False for fallback retry.

    Modes:
      - "raw": plain stream=False clone (no prompt modification)
      - "fence_nudge": stream=False + trailing anti-default_api fenced tool_call reminder (keeps tools)
      - "plain_text": stream=False + strip tools + plain-text reply reminder (guaranteed escape hatch)
    """
    if not body:
        return None
    try:
        payload = json.loads(body.decode("utf-8"))
    except (UnicodeDecodeError, json.JSONDecodeError):
        return None
    if not isinstance(payload, dict) or payload.get("stream") is not True:
        return None
    cloned = dict(payload)
    cloned["stream"] = False
    cloned.pop("stream_options", None)
    msgs = cloned.get("messages")
    if isinstance(msgs, list):
        if mode == "fence_nudge" and cloned.get("tools"):
            cloned["messages"] = _append_trailing_reminder(msgs, _FENCE_NUDGE_TEXT)
        elif mode == "plain_text":
            cloned.pop("tools", None)
            cloned.pop("tool_choice", None)
            cloned["messages"] = _append_trailing_reminder(msgs, _PLAIN_TEXT_ESCAPE_TEXT)
    elif mode == "plain_text":
        cloned.pop("tools", None)
        cloned.pop("tool_choice", None)
    return json.dumps(cloned, ensure_ascii=False, separators=(",", ":")).encode("utf-8")


def completion_json_to_sse_chunks(
    completion: dict,
    *,
    emit_role: bool = True,
    emit_reasoning: bool = True,
) -> list[bytes]:
    """Convert a non-streaming OpenAI chat.completion dict into standard SSE data chunks."""
    choices = completion.get("choices")
    if not isinstance(choices, list) or not choices:
        return []
    choice = choices[0] if isinstance(choices[0], dict) else {}
    message = choice.get("message") if isinstance(choice.get("message"), dict) else {}
    content = message.get("content")
    reasoning = message.get("reasoning_content")
    tool_calls = message.get("tool_calls")

    has_content = isinstance(content, str) and len(content) > 0
    has_tools = isinstance(tool_calls, list) and len(tool_calls) > 0
    if not has_content and not has_tools:
        return []

    chunk_id = str(completion.get("id") or f"chatcmpl-fallback-{int(time.time())}")
    created = int(completion.get("created") or time.time())
    model = str(completion.get("model") or "")

    def make_event(delta: dict, finish_reason: str | None = None, usage: dict | None = None) -> bytes:
        frame: dict = {
            "id": chunk_id,
            "object": "chat.completion.chunk",
            "created": created,
            "model": model,
            "choices": [{"index": 0, "delta": delta, "finish_reason": finish_reason}],
        }
        if usage is not None:
            frame["usage"] = usage
        return f"data: {json.dumps(frame, ensure_ascii=False, separators=(',', ':'))}\n\n".encode("utf-8")

    events: list[bytes] = []
    if emit_role:
        events.append(make_event({"role": "assistant"}))
    if emit_reasoning and isinstance(reasoning, str) and reasoning:
        events.append(make_event({"reasoning_content": reasoning}))
    if has_content:
        events.append(make_event({"content": content}))
    if has_tools:
        indexed_tcs = []
        for idx, tc in enumerate(tool_calls):
            if not isinstance(tc, dict):
                continue
            item = {
                "index": idx,
                "type": tc.get("type") or "function",
                "function": tc.get("function") or {},
            }
            if tc.get("id"):
                item["id"] = tc["id"]
            indexed_tcs.append(item)
        if indexed_tcs:
            events.append(make_event({"tool_calls": indexed_tcs}))

    finish_reason = choice.get("finish_reason") or ("tool_calls" if has_tools else "stop")
    usage = completion.get("usage") if isinstance(completion.get("usage"), dict) else None
    events.append(make_event({}, finish_reason=str(finish_reason), usage=usage))
    events.append(b"data: [DONE]\n\n")
    return events


DEFAULT_CONTEXT_LENGTH = 1000000
MAX_INLINE_PROMPT_BYTES = 3800000
MAX_ATTACHMENTS_PER_REQUEST = 9
ATTACHMENT_PART_TYPES = ("image_url", "input_image", "file", "input_file", "input_audio", "audio_url")
MAX_TOOL_DESC_CHARS = 320
MAX_PROP_DESC_CHARS = 160
OLD_TOOL_RESULT_MAX_CHARS = 1200


def _collapse_and_trim(text: str, limit: int) -> str:
    collapsed = " ".join(text.split())
    if len(collapsed) <= limit:
        return collapsed
    return collapsed[: max(1, limit - 1)].rstrip() + "…"


def _compact_schema_descriptions(node: object, max_prop_desc: int) -> bool:
    changed = False
    if isinstance(node, dict):
        desc = node.get("description")
        if isinstance(desc, str) and len(desc) > max_prop_desc:
            trimmed = _collapse_and_trim(desc, max_prop_desc)
            if trimmed != desc:
                node["description"] = trimmed
                changed = True
        for key in ("properties", "$defs", "definitions"):
            sub = node.get(key)
            if isinstance(sub, dict):
                for val in sub.values():
                    if _compact_schema_descriptions(val, max_prop_desc):
                        changed = True
        for key in ("items", "additionalProperties"):
            sub = node.get(key)
            if isinstance(sub, (dict, list)):
                if _compact_schema_descriptions(sub, max_prop_desc):
                    changed = True
        for key in ("anyOf", "oneOf", "allOf"):
            sub = node.get(key)
            if isinstance(sub, list):
                for val in sub:
                    if _compact_schema_descriptions(val, max_prop_desc):
                        changed = True
    elif isinstance(node, list):
        for item in node:
            if _compact_schema_descriptions(item, max_prop_desc):
                changed = True
    return changed


def compact_tools_schema(
    tools: list,
    max_tool_desc: int = MAX_TOOL_DESC_CHARS,
    max_prop_desc: int = MAX_PROP_DESC_CHARS,
) -> bool:
    changed = False
    for tool in tools:
        if not isinstance(tool, dict):
            continue
        fn = tool.get("function") if tool.get("type") == "function" and isinstance(tool.get("function"), dict) else tool
        if not isinstance(fn, dict):
            continue
        desc = fn.get("description")
        if isinstance(desc, str) and len(desc) > max_tool_desc:
            trimmed = _collapse_and_trim(desc, max_tool_desc)
            if trimmed != desc:
                fn["description"] = trimmed
                changed = True
        params = fn.get("parameters")
        if isinstance(params, dict) and _compact_schema_descriptions(params, max_prop_desc):
            changed = True
    return changed


def _stringify_tool_content(content: object) -> str | None:
    if isinstance(content, str):
        return None
    if content is None:
        return ""
    if isinstance(content, list):
        parts: list[str] = []
        for item in content:
            if isinstance(item, str):
                parts.append(item)
            elif isinstance(item, dict):
                txt = item.get("text")
                if isinstance(txt, str):
                    parts.append(txt)
                else:
                    parts.append(json.dumps(item, ensure_ascii=False))
            else:
                parts.append(str(item))
        return "\n".join(parts)
    return json.dumps(content, ensure_ascii=False)


def _estimate_message_text_bytes(msg: dict) -> int:
    total = 32
    content = msg.get("content")
    if isinstance(content, str):
        total += len(content.encode("utf-8"))
    elif isinstance(content, list):
        for part in content:
            if isinstance(part, dict):
                ptype = part.get("type")
                if ptype in ("text", "input_text") and isinstance(part.get("text"), str):
                    total += len(part["text"].encode("utf-8"))
                elif ptype == "image_url":
                    total += 64  # images are uploaded as binary attachments, not inline prompt text
            elif isinstance(part, str):
                total += len(part.encode("utf-8"))
    tcs = msg.get("tool_calls")
    if isinstance(tcs, list) and tcs:
        total += len(json.dumps(tcs, ensure_ascii=False, separators=(",", ":")).encode("utf-8"))
    return total


def _estimate_payload_text_bytes(messages: list, tools: object) -> int:
    total = sum(_estimate_message_text_bytes(m) for m in messages if isinstance(m, dict))
    if isinstance(tools, list) and tools:
        total += len(json.dumps(tools, ensure_ascii=False, separators=(",", ":")).encode("utf-8"))
    return total


def _group_atomic_turns(msgs: list[dict]) -> list[list[dict]]:
    groups: list[list[dict]] = []
    i = 0
    n = len(msgs)
    while i < n:
        m = msgs[i]
        if m.get("role") == "assistant" and isinstance(m.get("tool_calls"), list) and m.get("tool_calls"):
            grp = [m]
            i += 1
            while i < n and msgs[i].get("role") == "tool":
                grp.append(msgs[i])
                i += 1
            groups.append(grp)
        else:
            groups.append([m])
            i += 1
    return groups


def fit_messages_within_budget(
    payload: dict,
    max_prompt_bytes: int = MAX_INLINE_PROMPT_BYTES,
) -> bool:
    messages = payload.get("messages")
    if not isinstance(messages, list) or not messages or max_prompt_bytes <= 0:
        return False
    tools = payload.get("tools")
    if _estimate_payload_text_bytes(messages, tools) <= max_prompt_bytes:
        return False

    changed = False
    # Identify boundary of the most recent user turn / trailing tool batch (never trim newest outputs)
    last_user_idx = -1
    for idx in range(len(messages) - 1, -1, -1):
        if isinstance(messages[idx], dict) and messages[idx].get("role") == "user":
            last_user_idx = idx
            break
    protect_from = max(last_user_idx, len(messages) - 3)

    # Stage 1: slim oversized historical role=="tool" outputs before dropping any turns
    for idx, msg in enumerate(messages):
        if idx >= protect_from or not isinstance(msg, dict) or msg.get("role") != "tool":
            continue
        content = msg.get("content")
        if isinstance(content, str) and len(content) > OLD_TOOL_RESULT_MAX_CHARS:
            omitted = len(content) - 1100
            msg["content"] = f"{content[:700]}\n…[已精简旧工具输出中间 {omitted} 字符]…\n{content[-400:]}"
            changed = True

    if _estimate_payload_text_bytes(messages, tools) <= max_prompt_bytes:
        return changed

    # Stage 2: keep leading system messages + newest intact atomic turns within budget
    sys_msgs: list[dict] = []
    rest: list[dict] = []
    for idx, msg in enumerate(messages):
        if not isinstance(msg, dict):
            continue
        if not rest and msg.get("role") == "system":
            sys_msgs.append(msg)
        else:
            rest.append(msg)

    groups = _group_atomic_turns(rest)
    if len(groups) <= 1:
        return changed

    tools_bytes = (
        len(json.dumps(tools, ensure_ascii=False, separators=(",", ":")).encode("utf-8"))
        if isinstance(tools, list) and tools
        else 0
    )
    sys_bytes = sum(_estimate_message_text_bytes(m) for m in sys_msgs)
    marker_reserve = 220
    remaining = max_prompt_bytes - tools_bytes - sys_bytes - marker_reserve

    kept_groups: list[list[dict]] = []
    used = 0
    for grp in reversed(groups):
        gbytes = sum(_estimate_message_text_bytes(m) for m in grp)
        if kept_groups and (used + gbytes) > remaining:
            break
        kept_groups.append(grp)
        used += gbytes
    kept_groups.reverse()

    dropped_count = sum(len(g) for g in groups) - sum(len(g) for g in kept_groups)
    if dropped_count > 0:
        marker = {
            "role": "user",
            "content": f"[上下文窗口保护：已省略较早的 {dropped_count} 条历史消息，保留系统指令与最近完整对话及工具调用上下文]",
        }
        new_messages: list[dict] = list(sys_msgs)
        new_messages.append(marker)
        for grp in kept_groups:
            new_messages.extend(grp)
        payload["messages"] = new_messages
        changed = True
    return changed


def cap_attachments_in_messages(
    payload: dict,
    max_attachments: int = MAX_ATTACHMENTS_PER_REQUEST,
) -> bool:
    """Keep only the newest `max_attachments` image/file parts (reserving 1 slot for message.txt)."""
    messages = payload.get("messages")
    if not isinstance(messages, list) or not messages or max_attachments <= 0:
        return False

    seen = 0
    changed = False
    for msg in reversed(messages):
        if not isinstance(msg, dict):
            continue
        content = msg.get("content")
        if not isinstance(content, list):
            continue
        for idx in range(len(content) - 1, -1, -1):
            part = content[idx]
            if isinstance(part, dict) and part.get("type") in ATTACHMENT_PART_TYPES:
                seen += 1
                if seen > max_attachments:
                    content[idx] = {
                        "type": "text",
                        "text": "[已省略较早的历史图片/文件附件，以满足网页端单次最多 10 个附件限制]",
                    }
                    changed = True
    return changed


def normalize_chat_request_body(
    path: str,
    body: bytes | None,
    max_prompt_bytes: int = MAX_INLINE_PROMPT_BYTES,
    max_attachments: int = MAX_ATTACHMENTS_PER_REQUEST,
) -> bytes | None:
    if not body or path.split("?")[0] != "/v1/chat/completions":
        return body
    try:
        payload = json.loads(body.decode("utf-8"))
    except (UnicodeDecodeError, ValueError):
        return body
    if not isinstance(payload, dict):
        return body

    changed = False
    messages = payload.get("messages")
    if isinstance(messages, list):
        call_names: dict[str, str] = {}
        for msg in messages:
            if not isinstance(msg, dict):
                continue
            role = msg.get("role")
            if role == "developer":
                msg["role"] = "system"
                changed = True
            elif role == "assistant":
                tcs = msg.get("tool_calls")
                if isinstance(tcs, list):
                    for tc in tcs:
                        if isinstance(tc, dict):
                            cid = tc.get("id")
                            fn = tc.get("function")
                            fname = fn.get("name") if isinstance(fn, dict) else None
                            if isinstance(cid, str) and cid and isinstance(fname, str) and fname:
                                call_names[cid] = fname
            elif role == "tool":
                if not msg.get("name"):
                    cid = msg.get("tool_call_id")
                    if isinstance(cid, str) and cid in call_names:
                        msg["name"] = call_names[cid]
                        changed = True
                norm_content = _stringify_tool_content(msg.get("content"))
                if norm_content is not None:
                    msg["content"] = norm_content
                    changed = True

    if "max_completion_tokens" in payload and "max_tokens" not in payload:
        payload["max_tokens"] = payload["max_completion_tokens"]
        changed = True

    tools = payload.get("tools")
    if isinstance(tools, list) and tools:
        if compact_tools_schema(tools):
            changed = True

    if cap_attachments_in_messages(payload, max_attachments=max_attachments):
        changed = True

    if fit_messages_within_budget(payload, max_prompt_bytes=max_prompt_bytes):
        changed = True

    if not changed:
        return body
    return json.dumps(payload, ensure_ascii=False).encode("utf-8")


def enrich_models_response_body(
    path: str,
    body: bytes,
    default_context_length: int = DEFAULT_CONTEXT_LENGTH,
) -> bytes:
    if not body or path.split("?")[0] != "/v1/models":
        return body
    try:
        payload = json.loads(body.decode("utf-8"))
    except (UnicodeDecodeError, ValueError):
        return body
    if not isinstance(payload, dict) or not isinstance(payload.get("data"), list):
        return body

    changed = False
    for item in payload["data"]:
        if not isinstance(item, dict):
            continue
        mid = str(item.get("id") or "").lower()
        if not mid.startswith("gemini"):
            continue
        if any(kw in mid for kw in CHAT_MEDIA_EXCLUDE_KEYWORDS):
            continue
        if "context_length" not in item:
            item["context_length"] = default_context_length
            changed = True
        if "supports_vision" not in item:
            item["supports_vision"] = True
            changed = True
        if "input_modalities" not in item:
            item["input_modalities"] = ["text", "image"]
            changed = True

    if not changed:
        return body
    return json.dumps(payload, ensure_ascii=False).encode("utf-8")


def _extract_enabled_proxy_ids(payload: object) -> list[int | str]:
    items: list[object]
    if isinstance(payload, list):
        items = payload
    elif isinstance(payload, dict):
        raw_items = payload.get("items")
        if raw_items is None:
            raw_items = payload.get("proxies")
        items = raw_items if isinstance(raw_items, list) else []
    else:
        items = []

    ids: list[int | str] = []
    for item in items:
        if isinstance(item, dict):
            if item.get("enabled") is not False and item.get("id") is not None:
                ids.append(item["id"])
        elif isinstance(item, (int, str)):
            ids.append(item)
    return ids or [1]


class ResetCoordinator:
    def __init__(self) -> None:
        self._lock = threading.Lock()
        self._last_reset_at: float | None = None

    def try_reset_proxies(
        self,
        config: RelayConfig,
        http_open: Callable = loopback_urlopen,
        now_fn: Callable[[], float] = time.monotonic,
    ) -> dict:
        with self._lock:
            now = now_fn()
            if (
                self._last_reset_at is not None
                and (now - self._last_reset_at) < config.reset_debounce_sec
            ):
                return {"attempted": False, "debounced": True, "reset_ids": []}

            reset_ids: list[int | str] = []
            base_url = config.upstream.rstrip("/")
            headers = {"Authorization": f"Bearer {config.admin_token}"}
            try:
                list_req = urllib.request.Request(
                    f"{base_url}/admin/api/proxies",
                    method="GET",
                    headers=headers,
                )
                with http_open(list_req, timeout=config.admin_timeout_sec) as resp:
                    payload = json.loads(resp.read().decode("utf-8"))

                for pid in _extract_enabled_proxy_ids(payload):
                    reset_req = urllib.request.Request(
                        f"{base_url}/admin/api/proxies/{pid}/reset",
                        data=b"",
                        method="POST",
                        headers=headers,
                    )
                    with http_open(reset_req, timeout=config.admin_timeout_sec) as reset_resp:
                        reset_resp.read()
                    reset_ids.append(pid)

                self._last_reset_at = now_fn()
                return {"attempted": True, "debounced": False, "reset_ids": reset_ids}
            except (urllib.error.HTTPError, OSError, ValueError) as err:
                if isinstance(err, urllib.error.HTTPError):
                    try:
                        err.close()
                    except Exception:
                        pass
                self._last_reset_at = now_fn()
                return {
                    "attempted": True,
                    "debounced": False,
                    "reset_ids": reset_ids,
                    "error": type(err).__name__,
                }


class Relay(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    relay_config: RelayConfig | None = None
    reset_coordinator: ResetCoordinator | None = None
    probe_fn = staticmethod(probe_tcp_alive)
    http_open = staticmethod(loopback_urlopen)

    def _get_config(self) -> RelayConfig:
        if self.relay_config is None:
            self.relay_config = build_default_config()
        return self.relay_config

    def _get_coordinator(self) -> ResetCoordinator:
        if self.reset_coordinator is None:
            self.reset_coordinator = ResetCoordinator()
        return self.reset_coordinator

    def _build_upstream_request(self, config: RelayConfig, body: bytes | None) -> urllib.request.Request:
        target = config.upstream.rstrip("/") + self.path
        request = urllib.request.Request(target, data=body, method=self.command)
        for name, value in self.headers.items():
            if name.lower() not in HOP_BY_HOP:
                request.add_header(name, value)
        request.add_header("Authorization", f"Bearer {config.api_key}")
        return request

    def _send_json_error(self, status: int, payload_obj: dict) -> None:
        payload = json.dumps(payload_obj, ensure_ascii=False).encode("utf-8")
        self.send_response(status)
        self.send_header("Content-Type", "application/json; charset=utf-8")
        self.send_header("Content-Length", str(len(payload)))
        self.send_header("Connection", "close")
        self.end_headers()
        try:
            self.wfile.write(payload)
            self.wfile.flush()
        except (BrokenPipeError, ConnectionResetError, OSError):
            pass

    def _send_buffered_response(self, status: int, headers, body: bytes) -> None:
        self.send_response(status)
        for name, value in headers.items():
            if name.lower() not in HOP_BY_HOP:
                self.send_header(name, value)
        self.send_header("Content-Length", str(len(body)))
        self.send_header("Connection", "close")
        self.end_headers()
        try:
            if body:
                self.wfile.write(body)
            self.wfile.flush()
        except (BrokenPipeError, ConnectionResetError, OSError):
            pass

    def _try_nonstream_sse_fallback(
        self,
        config: RelayConfig,
        request_body: bytes,
        *,
        emit_role: bool,
        emit_reasoning: bool,
    ) -> list[bytes]:
        # Two-stage recovery:
        #   1) fence_nudge (keeps tools, reminds model not to invoke dropped native default_api)
        #   2) plain_text (drops tools for this single turn so model cannot loop on default_api)
        candidate_modes = ("fence_nudge", "plain_text")
        seen_bodies: set[bytes] = set()
        for idx, mode in enumerate(candidate_modes):
            nonstream_body = build_nonstream_fallback_body(request_body, mode=mode)
            if not nonstream_body or nonstream_body in seen_bodies:
                continue
            seen_bodies.add(nonstream_body)
            if config.transient_retry_delay_sec > 0:
                time.sleep(min(config.transient_retry_delay_sec, 1.0 if idx == 0 else 1.5))
            fb_req = self._build_upstream_request(config, nonstream_body)
            try:
                with self.http_open(fb_req, timeout=config.upstream_timeout_sec) as fb_resp:
                    fb_status = fb_resp.status if hasattr(fb_resp, "status") else fb_resp.code
                    if fb_status != 200:
                        continue
                    raw = fb_resp.read()
            except (urllib.error.HTTPError, OSError, http.client.HTTPException):
                continue
            try:
                parsed = json.loads(raw.decode("utf-8"))
            except (UnicodeDecodeError, json.JSONDecodeError):
                continue
            if not isinstance(parsed, dict):
                continue
            events = completion_json_to_sse_chunks(
                parsed,
                emit_role=emit_role,
                emit_reasoning=emit_reasoning,
            )
            if events:
                return events
        return []

    def _stream_chat_sse_with_fallback(
        self,
        upstream_resp,
        config: RelayConfig,
        request_body: bytes,
    ) -> None:
        with upstream_resp:
            status = upstream_resp.status if hasattr(upstream_resp, "status") else upstream_resp.code
            self.send_response(status)
            for name, value in upstream_resp.headers.items():
                if name.lower() not in HOP_BY_HOP and name.lower() != "content-length":
                    self.send_header(name, value)
            self.send_header("Connection", "close")
            self.end_headers()

            read_fn = getattr(upstream_resp, "read1", None) or upstream_resp.read
            buf = b""
            saw_role = False
            saw_reasoning = False
            saw_output = False
            swallowed_error_line: bytes | None = None

            try:
                while True:
                    chunk = read_fn(4096)
                    if not chunk:
                        break
                    buf += chunk
                    while b"\n" in buf:
                        line, buf = buf.split(b"\n", 1)
                        full_line = line + b"\n"
                        stripped = line.strip()
                        if stripped.startswith(b"data:"):
                            data_part = stripped[5:].strip()
                            if data_part and data_part != b"[DONE]":
                                try:
                                    ev = json.loads(data_part.decode("utf-8"))
                                except (UnicodeDecodeError, json.JSONDecodeError):
                                    ev = None
                                if isinstance(ev, dict):
                                    if "error" in ev and not saw_output and is_retryable_sse_error(ev["error"]):
                                        swallowed_error_line = full_line
                                        break
                                    choices = ev.get("choices")
                                    if isinstance(choices, list) and choices and isinstance(choices[0], dict):
                                        delta = choices[0].get("delta")
                                        if isinstance(delta, dict):
                                            if delta.get("role"):
                                                saw_role = True
                                            if delta.get("reasoning_content"):
                                                saw_reasoning = True
                                            if delta.get("content") or delta.get("tool_calls"):
                                                saw_output = True
                        self.wfile.write(full_line)
                        self.wfile.flush()
                    if swallowed_error_line is not None:
                        break

                if swallowed_error_line is None and buf:
                    self.wfile.write(buf)
                    self.wfile.flush()
            except (BrokenPipeError, ConnectionResetError, OSError, http.client.HTTPException):
                return

        if swallowed_error_line is not None:
            fallback_events = self._try_nonstream_sse_fallback(
                config,
                request_body,
                emit_role=not saw_role,
                emit_reasoning=not saw_reasoning,
            )
            try:
                if fallback_events:
                    for ev_bytes in fallback_events:
                        self.wfile.write(ev_bytes)
                    self.wfile.flush()
                else:
                    self.wfile.write(swallowed_error_line)
                    if not swallowed_error_line.endswith(b"\n\n"):
                        self.wfile.write(b"\n")
                    self.wfile.write(b"data: [DONE]\n\n")
                    self.wfile.flush()
            except (BrokenPipeError, ConnectionResetError, OSError):
                pass

    def _stream_response(
        self,
        upstream_resp,
        *,
        config: RelayConfig | None = None,
        request_body: bytes | None = None,
        route_path: str = "",
    ) -> None:
        status = upstream_resp.status if hasattr(upstream_resp, "status") else upstream_resp.code
        ct = (upstream_resp.headers.get("Content-Type") or "").lower() if hasattr(upstream_resp, "headers") else ""
        if (
            config is not None
            and status == 200
            and route_path == "/v1/chat/completions"
            and "text/event-stream" in ct
        ):
            if request_body and build_nonstream_fallback_body(request_body, mode="raw") is not None:
                self._stream_chat_sse_with_fallback(upstream_resp, config, request_body)
                return

        with upstream_resp:
            self.send_response(status)
            for name, value in upstream_resp.headers.items():
                if name.lower() not in HOP_BY_HOP:
                    self.send_header(name, value)
            self.send_header("Connection", "close")
            self.end_headers()
            read_fn = getattr(upstream_resp, "read1", None) or upstream_resp.read
            try:
                while True:
                    chunk = read_fn(4096)
                    if not chunk:
                        break
                    self.wfile.write(chunk)
                    self.wfile.flush()
            except (BrokenPipeError, ConnectionResetError, OSError, http.client.HTTPException):
                pass

    def _read_request_body(self) -> tuple[bytes | None, bool]:
        te = (self.headers.get("Transfer-Encoding") or "").lower()
        if "chunked" in te:
            chunks: list[bytes] = []
            while True:
                line = self.rfile.readline(65536)
                if not line:
                    return None, False
                size_str = line.split(b";", 1)[0].strip()
                try:
                    chunk_size = int(size_str, 16)
                except ValueError:
                    return None, False
                if chunk_size < 0:
                    return None, False
                if chunk_size == 0:
                    while True:
                        trailer = self.rfile.readline(65536)
                        if not trailer or trailer in (b"\r\n", b"\n"):
                            break
                    break
                data = self.rfile.read(chunk_size)
                if len(data) != chunk_size:
                    return None, False
                chunks.append(data)
                crlf = self.rfile.readline(4)
                if not crlf:
                    return None, False
            return b"".join(chunks), True

        raw_len = self.headers.get("Content-Length")
        if raw_len is None or raw_len.strip() == "":
            return None, True
        try:
            length = int(raw_len.strip())
        except ValueError:
            return None, False
        if length < 0:
            return None, False
        return (self.rfile.read(length) if length > 0 else None), True

    def _forward(self) -> None:
        config = self._get_config()
        route_path = self.path.split("?")[0]
        if self.command == "GET" and route_path == "/_relay/health":
            self._send_json_error(
                200,
                {
                    "ok": True,
                    "upstream": config.upstream,
                    "proxy_enabled": config.proxy_enabled,
                    "proxy_host": config.proxy_host,
                    "proxy_port": config.proxy_port,
                    "context_length": config.context_length,
                },
            )
            return

        coordinator = self._get_coordinator()
        body, ok = self._read_request_body()
        if not ok:
            self._send_json_error(
                400,
                {"error": {"type": "invalid_request_error", "message": "Invalid Content-Length or chunked request body."}},
            )
            return
        if self.command == "POST" and body:
            body = normalize_chat_request_body(
                self.path,
                body,
                max_prompt_bytes=config.max_inline_prompt_bytes,
                max_attachments=config.max_attachments,
            )

        request = self._build_upstream_request(config, body)
        try:
            upstream_resp = self.http_open(request, timeout=config.upstream_timeout_sec)
        except urllib.error.HTTPError as err:
            try:
                err_body = err.read()
                err_headers = err.headers
                err_code = err.code
            finally:
                err.close()

            if err_code != 502:
                self._send_buffered_response(err_code, err_headers, err_body)
                return

            if is_proxy_unavailable_error(err_code, err_body):
                if (
                    config.proxy_enabled
                    and config.proxy_host
                    and config.proxy_port > 0
                    and not self.probe_fn(config.proxy_host, config.proxy_port, config.probe_timeout_sec)
                ):
                    self._send_json_error(
                        502,
                        {
                            "error": {
                                "type": "local_proxy_unreachable",
                                "message": f"本机代理 {config.proxy_host}:{config.proxy_port} 未连通，请检查本地代理软件（如 Clash Verge）是否已开启。",
                            }
                        },
                    )
                    return

                coordinator.try_reset_proxies(config, http_open=self.http_open)
            elif is_transient_502_error(err_code, err_body):
                if config.transient_retry_delay_sec > 0:
                    time.sleep(config.transient_retry_delay_sec)
            else:
                self._send_buffered_response(err_code, err_headers, err_body)
                return

            retry_request = self._build_upstream_request(config, body)
            try:
                retry_resp = self.http_open(retry_request, timeout=config.upstream_timeout_sec)
            except urllib.error.HTTPError as retry_err:
                try:
                    retry_body = retry_err.read()
                    retry_headers = retry_err.headers
                    retry_code = retry_err.code
                finally:
                    retry_err.close()
                self._send_buffered_response(retry_code, retry_headers, retry_body)
                return
            except OSError as retry_err:
                self._send_json_error(
                    502,
                    {"error": {"message": f"relay cannot reach the local interface: {retry_err}"}},
                )
                return

            self._stream_response(retry_resp, config=config, request_body=body, route_path=route_path)
            return
        except OSError as err:
            self._send_json_error(
                502,
                {"error": {"message": f"relay cannot reach the local interface: {err}"}},
            )
            return

        if self.command == "GET" and route_path == "/v1/models":
            with upstream_resp:
                status = upstream_resp.status if hasattr(upstream_resp, "status") else upstream_resp.code
                raw_body = upstream_resp.read()
                resp_headers = upstream_resp.headers
            if status == 200:
                raw_body = enrich_models_response_body(
                    self.path,
                    raw_body,
                    default_context_length=config.context_length,
                )
            self._send_buffered_response(status, resp_headers, raw_body)
            return

        self._stream_response(upstream_resp, config=config, request_body=body, route_path=route_path)

    do_GET = do_POST = do_DELETE = do_OPTIONS = do_PUT = do_PATCH = do_HEAD = _forward

    def log_message(self, *args):
        if sys.stderr is not None:
            try:
                sys.stderr.write("%s %s\n" % (self.command, self.path.split("?")[0]))
            except OSError:
                pass


def make_relay_handler(
    config: RelayConfig,
    reset_coordinator: ResetCoordinator | None = None,
    probe_fn: Callable[[str, int, float], bool] = probe_tcp_alive,
    http_open: Callable = loopback_urlopen,
) -> type[Relay]:
    coordinator = reset_coordinator or ResetCoordinator()

    class ConfiguredRelay(Relay):
        relay_config = config
        reset_coordinator = coordinator

    ConfiguredRelay.probe_fn = staticmethod(probe_fn)
    ConfiguredRelay.http_open = staticmethod(http_open)
    return ConfiguredRelay


def build_default_config(base_dir: Path | None = None, stack_config=None) -> RelayConfig:
    secret_base = base_dir
    if secret_base is None and stack_config is not None:
        secret_base = stack_config.root
    api_key = load_secret_text("api-key.txt", base_dir=secret_base)
    try:
        admin_token = load_secret_text("admin-token.txt", base_dir=secret_base)
    except FileNotFoundError:
        admin_token = ""

    if stack_config is None:
        rc = _load_runtime_config_module()
        if rc is not None:
            stack_config = rc.load_stack_config(
                root=base_dir if base_dir is not None else None,
                probe_proxy=False,
            )

    if stack_config is not None:
        return RelayConfig(
            upstream=stack_config.gateway.base_url,
            api_key=api_key,
            admin_token=admin_token,
            proxy_host=stack_config.proxy.host,
            proxy_port=stack_config.proxy.port,
            proxy_enabled=stack_config.proxy.enabled,
            context_length=stack_config.relay.context_length,
            max_inline_prompt_bytes=stack_config.relay.max_inline_prompt_bytes,
        )
    return RelayConfig(api_key=api_key, admin_token=admin_token)


class RelayHTTPServer(ThreadingHTTPServer):
    # On Windows, SO_REUSEADDR allows multiple processes to bind the same port simultaneously.
    allow_reuse_address = sys.platform != "win32"
    daemon_threads = True
    error_log_path: Path | None = None

    def handle_error(self, request, client_address) -> None:
        exc_type, exc_val, _ = sys.exc_info()
        if exc_type is not None and issubclass(
            exc_type, (BrokenPipeError, ConnectionResetError, ConnectionAbortedError)
        ):
            return
        try:
            err_log = self.error_log_path or (Path(__file__).resolve().parents[1] / "relay-error.log")
            with err_log.open("a", encoding="utf-8") as fh:
                fh.write(f"[{time.strftime('%Y-%m-%d %H:%M:%S')}] {client_address}: {exc_type.__name__ if exc_type else 'Error'}: {exc_val}\n")
        except OSError:
            pass


def parse_args(argv: list[str] | None = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(description="Local relay for the decoupled web-quota stack")
    parser.add_argument("positional_port", nargs="?", type=int, help="Legacy positional listen port")
    parser.add_argument("--host", default=None, help="Listen host (default from config)")
    parser.add_argument("--port", type=int, default=None, help="Listen port (default from config)")
    parser.add_argument("--upstream", default=None, help="Upstream gateway base URL")
    parser.add_argument("--proxy-host", default=None, help="Local proxy host for availability probe")
    parser.add_argument("--proxy-port", type=int, default=None, help="Local proxy port for availability probe")
    parser.add_argument("--config", default=None, help="Optional path to stack-config.json")
    parser.add_argument("--root", default=None, help="Optional stack root directory")
    return parser.parse_args(argv)


def main(argv: list[str] | None = None) -> None:
    ns = parse_args(sys.argv[1:] if argv is None else argv)
    rc = _load_runtime_config_module()
    stack_cfg = (
        rc.load_stack_config(root=ns.root, config_path=ns.config, probe_proxy=True)
        if rc is not None
        else None
    )
    host = ns.host or (stack_cfg.relay.host if stack_cfg else "127.0.0.1")
    port = (
        ns.port
        if ns.port is not None
        else (ns.positional_port if ns.positional_port is not None else (stack_cfg.relay.port if stack_cfg else 8084))
    )
    config = build_default_config(
        base_dir=Path(ns.root) if ns.root else None,
        stack_config=stack_cfg,
    )
    if ns.upstream:
        config.upstream = ns.upstream.rstrip("/")
    if ns.proxy_host is not None:
        config.proxy_host = ns.proxy_host
    if ns.proxy_port is not None:
        config.proxy_port = ns.proxy_port
        config.proxy_enabled = ns.proxy_port > 0

    coordinator = ResetCoordinator()
    handler_cls = make_relay_handler(config=config, reset_coordinator=coordinator)
    server = RelayHTTPServer((host, port), handler_cls)
    if stack_cfg is not None:
        server.error_log_path = stack_cfg.root / "relay-error.log"
    if sys.stdout is not None:
        try:
            print(f"relay listening on http://{host}:{port} -> {config.upstream}", flush=True)
        except OSError:
            pass
    server.serve_forever()


if __name__ == "__main__":
    main()
