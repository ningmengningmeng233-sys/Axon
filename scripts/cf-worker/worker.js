/**
 * MIT License
 *
 * Adapted from shamisen-dev/gemini-mcp-hub@4386e36d (cf-worker/worker.js)
 * Copyright (c) 2026 Gemini MCP Hub Contributors
 *
 * Permission is hereby granted, free of charge, to any person obtaining a copy
 * of this software and associated documentation files (the "Software"), to deal
 * in the Software without restriction, including without limitation the rights
 * to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
 * copies of the Software, and to permit persons to whom the Software is
 * furnished to do so, subject to the following conditions:
 *
 * The above copyright notice and this permission notice shall be included in all
 * copies or substantial portions of the Software.
 *
 * THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
 * IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
 * FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
 * AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
 * LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
 * OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
 * SOFTWARE.
 */

/**
 * 智枢可选固定域名 Cloudflare Worker 隧道中转模板（基于 MIT 模板按 Q2 安全裁决加固）
 *
 * 重要说明：
 * 1. 固定域名受 Cloudflare Workers/Durable Objects 免费额度与账户条件限制，且流量经
 *    Cloudflare TLS 终止中转（请勿将其视为端到端零信任明文不可见通道）。
 * 2. 凭据严格分离：
 *    - Secret `TUNNEL_TOKEN`：仅用于 `/__tunnel` WebSocket 隧道控制面建连鉴权，绝不透传至上游；
 *    - Secret `MCP_ACCESS_TOKEN`（可选，独立于 `TUNNEL_TOKEN`）：用于在 Worker 边缘前置校验
 *      `/mcp` 业务调用；若未配置则由本地智枢 `/mcp` 自行校验独立可撤销业务凭据。
 *    - 若 `TUNNEL_TOKEN` 与 `MCP_ACCESS_TOKEN` 被误配为相同值，Worker 将拒绝服务（fail-closed）。
 * 3. 路径白名单隔离：
 *    - 仅放行 `/__tunnel`（控制面 WebSocket）、`/mcp` 与 `/health`（仅 GET/HEAD）；
 *    - 明确屏蔽并永不开放或透传 WebQuota 8084 管理接口及其他任何路径（统一返回 404）。
 * 4. 超时与断流契约：
 *    - 响应首部超时：180s（HEAD_TIMEOUT_MS）；
 *    - 收到响应头后切为流式空闲超时：120s（STREAM_IDLE_TIMEOUT_MS），每收到分片重置计时；
 *    - 隧道断线或客户端取消时立即中止在途旧请求，不缓存、不重放。
 *
 * 部署绑定参考：
 * - Durable Object binding: `TUNNEL_HUB`（class `TunnelHub`，SQLite-backed）
 * - Secret binding (必需): `TUNNEL_TOKEN`
 * - Secret binding (可选): `MCP_ACCESS_TOKEN`（必须与 `TUNNEL_TOKEN` 不同）
 */

import { DurableObject } from "cloudflare:workers";

const HEAD_TIMEOUT_MS = 180_000;
const STREAM_IDLE_TIMEOUT_MS = 120_000;
const MAX_REQUEST_BODY_BYTES = 4 * 1024 * 1024;

const ALLOWED_BUSINESS_PATHS = new Set(["/mcp", "/health"]);
const ALLOWED_MCP_METHODS = new Set(["GET", "POST", "DELETE", "OPTIONS"]);
const ALLOWED_HEALTH_METHODS = new Set(["GET", "HEAD"]);

const STRIP_REQUEST_HEADERS = new Set([
  "host",
  "connection",
  "keep-alive",
  "content-length",
  "transfer-encoding",
  "upgrade",
  "te",
  "proxy-authorization",
  "forwarded",
  "x-forwarded-for",
  "x-forwarded-host",
  "x-forwarded-proto",
  "x-real-ip",
  "tailscale-funnel-request",
]);

const STRIP_RESPONSE_HEADERS = new Set([
  "transfer-encoding",
  "connection",
  "keep-alive",
]);

function timingSafeEqual(a, b) {
  const enc = new TextEncoder();
  const ab = enc.encode(typeof a === "string" ? a : "");
  const bb = enc.encode(typeof b === "string" ? b : "");
  if (ab.length === 0 || bb.length === 0) return false;
  const maxLen = Math.max(ab.length, bb.length);
  let diff = ab.length ^ bb.length;
  for (let i = 0; i < maxLen; i++) {
    const x = i < ab.length ? ab[i] : 0;
    const y = i < bb.length ? bb[i] : 0;
    diff |= x ^ y;
  }
  return diff === 0;
}

function extractBearerToken(request) {
  const auth = request.headers.get("authorization") || "";
  const m = /^\s*Bearer\s+(.+)$/i.exec(auth);
  return m ? m[1].trim() : "";
}

async function readRequestBodyBounded(request, maxBytes) {
  if (!request.body) return new Uint8Array(0);
  const reader = request.body.getReader();
  const chunks = [];
  let total = 0;
  try {
    while (true) {
      const { done, value } = await reader.read();
      if (done) break;
      if (!value || value.byteLength === 0) continue;
      total += value.byteLength;
      if (total > maxBytes) {
        try {
          await reader.cancel();
        } catch {}
        return null;
      }
      chunks.push(value);
    }
  } finally {
    try {
      reader.releaseLock();
    } catch {}
  }
  const merged = new Uint8Array(total);
  let offset = 0;
  for (const chunk of chunks) {
    merged.set(chunk, offset);
    offset += chunk.byteLength;
  }
  return merged;
}

function hasRawPathConfusion(rawUrl) {
  const schemeEnd = rawUrl.indexOf("://");
  const pathStart = schemeEnd >= 0 ? rawUrl.indexOf("/", schemeEnd + 3) : rawUrl.indexOf("/");
  if (pathStart < 0) return false;
  const queryStart = rawUrl.indexOf("?", pathStart);
  const hashStart = rawUrl.indexOf("#", pathStart);
  let end = rawUrl.length;
  if (queryStart >= 0 && queryStart < end) end = queryStart;
  if (hashStart >= 0 && hashStart < end) end = hashStart;
  const rawPath = rawUrl.slice(pathStart, end);
  return rawPath.includes("\\") || /%2f|%5c|%2e/i.test(rawPath);
}

function jsonNoStore(payload, status) {
  return new Response(JSON.stringify(payload), {
    status,
    headers: {
      "content-type": "application/json; charset=utf-8",
      "cache-control": "no-store",
    },
  });
}

function bytesToBase64(bytes) {
  if (!bytes || bytes.length === 0) return "";
  let binary = "";
  const chunk = 0x8000;
  for (let i = 0; i < bytes.length; i += chunk) {
    binary += String.fromCharCode.apply(null, bytes.subarray(i, i + chunk));
  }
  return btoa(binary);
}

function base64ToBytes(b64) {
  if (!b64) return new Uint8Array(0);
  const bin = atob(b64);
  const out = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
  return out;
}

export class TunnelHub extends DurableObject {
  constructor(ctx, env) {
    super(ctx, env);
    this.pending = new Map();
    this.ctx.setWebSocketAutoResponse(new WebSocketRequestResponsePair("ping", "pong"));
  }

  _hasMisconfiguredSharedSecret() {
    const tunnelToken = this.env.TUNNEL_TOKEN || "";
    const mcpToken = this.env.MCP_ACCESS_TOKEN || "";
    return Boolean(tunnelToken && mcpToken && timingSafeEqual(tunnelToken, mcpToken));
  }

  _abortEntry(reqId, entry, err, sendAbortFrame) {
    if (entry.timer !== null) {
      clearTimeout(entry.timer);
      entry.timer = null;
    }
    this.pending.delete(reqId);
    if (sendAbortFrame && entry.ws) {
      try {
        entry.ws.send(JSON.stringify({ type: "abort", id: reqId }));
      } catch {
        // 隧道已断开，无需重试或缓存
      }
    }
    if (!entry.headSettled) {
      entry.headSettled = true;
      entry.closed = true;
      entry.rejectHead(err);
      return;
    }
    if (!entry.closed) {
      entry.closed = true;
      if (entry.controller) {
        try {
          entry.controller.error(err);
        } catch {
          // 流已关闭
        }
      } else {
        entry.errorBeforeStream = err;
      }
    }
  }

  _armIdleTimer(reqId, entry) {
    if (entry.timer !== null) {
      clearTimeout(entry.timer);
      entry.timer = null;
    }
    if (entry.closed) return;
    entry.timer = setTimeout(() => {
      if (!entry.closed) {
        const timeoutErr = new Error("Upstream stream idle timeout");
        timeoutErr.isTimeout = true;
        this._abortEntry(reqId, entry, timeoutErr, true);
      }
    }, STREAM_IDLE_TIMEOUT_MS);
  }

  _abortPendingForSocket(targetWs, reason) {
    const err = new Error(reason);
    for (const [id, entry] of Array.from(this.pending.entries())) {
      if (!targetWs || entry.ws === targetWs) {
        this._abortEntry(id, entry, err, false);
      }
    }
  }

  async fetch(request) {
    if (this._hasMisconfiguredSharedSecret()) {
      return jsonNoStore(
        {
          ok: false,
          error: "credential_separation_violated",
          message: "TUNNEL_TOKEN and MCP_ACCESS_TOKEN must be distinct secrets.",
        },
        500,
      );
    }

    const url = new URL(request.url);
    if (hasRawPathConfusion(request.url)) {
      return jsonNoStore({ ok: false, error: "path_not_allowed" }, 404);
    }

    // 控制面：仅用于建立本地到 Worker 的 WebSocket 反向隧道（严格校验 TUNNEL_TOKEN）
    if (url.pathname === "/__tunnel") {
      if ((request.headers.get("upgrade") || "").toLowerCase() !== "websocket") {
        return new Response("Expected WebSocket", {
          status: 426,
          headers: { "cache-control": "no-store" },
        });
      }
      if (!this.env.TUNNEL_TOKEN) {
        return jsonNoStore(
          { ok: false, error: "tunnel_token_not_configured" },
          503,
        );
      }
      const token = extractBearerToken(request);
      if (!timingSafeEqual(token, this.env.TUNNEL_TOKEN)) {
        return jsonNoStore({ ok: false, error: "unauthorized" }, 401);
      }
      for (const old of this.ctx.getWebSockets("tunnel")) {
        this._abortPendingForSocket(old, "Tunnel replaced");
        try {
          old.close(1000, "replaced");
        } catch {
          // 忽略已关闭连接
        }
      }
      const pair = new WebSocketPair();
      const [client, server] = Object.values(pair);
      this.ctx.acceptWebSocket(server, ["tunnel"]);
      return new Response(null, { status: 101, webSocket: client });
    }

    // 业务面路径白名单：仅放行 /mcp 与 /health，屏蔽 WebQuota 8084 管理接口及一切其他路径
    if (!ALLOWED_BUSINESS_PATHS.has(url.pathname)) {
      return jsonNoStore({ ok: false, error: "path_not_allowed" }, 404);
    }

    const method = request.method.toUpperCase();
    if (url.pathname === "/health" && !ALLOWED_HEALTH_METHODS.has(method)) {
      return jsonNoStore({ ok: false, error: "method_not_allowed" }, 405);
    }
    if (url.pathname === "/mcp" && !ALLOWED_MCP_METHODS.has(method)) {
      return jsonNoStore({ ok: false, error: "method_not_allowed" }, 405);
    }

    // 严禁使用隧道管理凭据调用业务面
    const bearer = extractBearerToken(request);
    if (bearer && this.env.TUNNEL_TOKEN && timingSafeEqual(bearer, this.env.TUNNEL_TOKEN)) {
      return jsonNoStore(
        {
          ok: false,
          error: "forbidden_tunnel_token_on_business_path",
          message: "TUNNEL_TOKEN cannot be used to call business endpoints.",
        },
        403,
      );
    }

    // 若配置了独立的 Worker 边缘 MCP 访问凭据，仅在 /mcp 上校验
    if (url.pathname === "/mcp" && this.env.MCP_ACCESS_TOKEN) {
      if (!timingSafeEqual(bearer, this.env.MCP_ACCESS_TOKEN)) {
        return jsonNoStore({ ok: false, error: "unauthorized" }, 401);
      }
    }

    const sockets = this.ctx.getWebSockets("tunnel");
    if (sockets.length === 0) {
      return jsonNoStore(
        { ok: false, error: "local_hub_offline", message: "Local PC tunnel is not connected." },
        503,
      );
    }
    const ws = sockets[sockets.length - 1];
    const reqId = crypto.randomUUID();

    const fwdHeaders = {};
    for (const [k, v] of request.headers.entries()) {
      const lk = k.toLowerCase();
      if (STRIP_REQUEST_HEADERS.has(lk) || lk.startsWith("cf-")) continue;
      if (url.pathname === "/health" && lk === "authorization") continue;
      fwdHeaders[k] = v;
    }

    let bodyBase64 = "";
    if (url.pathname === "/mcp" && method !== "GET" && method !== "HEAD" && method !== "OPTIONS") {
      const contentLenHeader = request.headers.get("content-length");
      if (contentLenHeader) {
        const parsedLen = Number.parseInt(contentLenHeader, 10);
        if (Number.isFinite(parsedLen) && parsedLen > MAX_REQUEST_BODY_BYTES) {
          return jsonNoStore({ ok: false, error: "payload_too_large" }, 413);
        }
      }
      const buf = await readRequestBodyBounded(request, MAX_REQUEST_BODY_BYTES);
      if (buf === null) {
        return jsonNoStore({ ok: false, error: "payload_too_large" }, 413);
      }
      if (buf.byteLength > 0) {
        bodyBase64 = bytesToBase64(buf);
      }
    }

    let resolveHead;
    let rejectHead;
    const headPromise = new Promise((res, rej) => {
      resolveHead = res;
      rejectHead = rej;
    });

    const entry = {
      ws,
      headSettled: false,
      resolveHead,
      rejectHead,
      controller: null,
      closed: false,
      queuedChunks: [],
      endedBeforeStream: false,
      errorBeforeStream: null,
      timer: null,
    };

    entry.timer = setTimeout(() => {
      if (!entry.headSettled) {
        const timeoutErr = new Error("Upstream response head timeout");
        timeoutErr.isTimeout = true;
        this._abortEntry(reqId, entry, timeoutErr, true);
      }
    }, HEAD_TIMEOUT_MS);

    const stream = new ReadableStream({
      start: (controller) => {
        entry.controller = controller;
        for (const chunk of entry.queuedChunks) {
          controller.enqueue(chunk);
        }
        entry.queuedChunks = [];
        if (entry.errorBeforeStream) {
          controller.error(entry.errorBeforeStream);
        } else if (entry.endedBeforeStream) {
          controller.close();
        }
      },
      cancel: () => {
        if (!entry.closed) {
          entry.closed = true;
          if (entry.timer !== null) {
            clearTimeout(entry.timer);
            entry.timer = null;
          }
          this.pending.delete(reqId);
          try {
            ws.send(JSON.stringify({ type: "abort", id: reqId }));
          } catch {
            // 连接已关闭，不做缓存或重放
          }
        }
      },
    });

    this.pending.set(reqId, entry);

    try {
      ws.send(
        JSON.stringify({
          type: "req",
          id: reqId,
          method,
          path: url.pathname + url.search,
          headers: fwdHeaders,
          bodyBase64,
        }),
      );
    } catch (err) {
      if (entry.timer !== null) {
        clearTimeout(entry.timer);
        entry.timer = null;
      }
      entry.closed = true;
      this.pending.delete(reqId);
      return jsonNoStore(
        { ok: false, error: "tunnel_send_failed", detail: String(err?.message || err) },
        502,
      );
    }

    try {
      const head = await headPromise;
      const outHeaders = new Headers();
      if (Array.isArray(head.headers)) {
        for (const [k, v] of head.headers) {
          const lk = String(k).toLowerCase();
          if (STRIP_RESPONSE_HEADERS.has(lk)) continue;
          outHeaders.append(k, String(v));
        }
      }
      if (!outHeaders.has("cache-control")) {
        outHeaders.set("cache-control", "no-store");
      }
      return new Response(stream, {
        status: head.status || 200,
        headers: outHeaders,
      });
    } catch (err) {
      const status = err && err.isTimeout ? 504 : 502;
      return jsonNoStore(
        { ok: false, error: status === 504 ? "upstream_timeout" : "upstream_error", detail: String(err?.message || err) },
        status,
      );
    }
  }

  webSocketMessage(ws, message) {
    if (typeof message !== "string") return;
    if (message === "ping") {
      try {
        ws.send("pong");
      } catch {
        // 忽略心跳发送失败
      }
      return;
    }
    let msg;
    try {
      msg = JSON.parse(message);
    } catch {
      return;
    }
    if (!msg || typeof msg.id !== "string") return;
    const entry = this.pending.get(msg.id);
    if (!entry || entry.closed || entry.ws !== ws) return;

    if (msg.type === "res_head") {
      if (!entry.headSettled) {
        entry.headSettled = true;
        this._armIdleTimer(msg.id, entry);
        entry.resolveHead({ status: msg.status || 200, headers: msg.headers || [] });
      }
    } else if (msg.type === "res_chunk") {
      this._armIdleTimer(msg.id, entry);
      let bytes;
      try {
        bytes = base64ToBytes(msg.dataBase64 || "");
      } catch {
        this._abortEntry(msg.id, entry, new Error("Invalid upstream chunk encoding"), true);
        return;
      }
      if (bytes.length > 0) {
        if (entry.controller) {
          try {
            entry.controller.enqueue(bytes);
          } catch {
            // 下游已关闭，立即中止旧请求
            this._abortEntry(msg.id, entry, new Error("Downstream stream closed"), true);
          }
        } else {
          entry.queuedChunks.push(bytes);
        }
      }
    } else if (msg.type === "res_end") {
      if (entry.timer !== null) {
        clearTimeout(entry.timer);
        entry.timer = null;
      }
      this.pending.delete(msg.id);
      if (!entry.headSettled) {
        entry.headSettled = true;
        entry.resolveHead({ status: 204, headers: [] });
      }
      entry.closed = true;
      if (entry.controller) {
        try {
          entry.controller.close();
        } catch {
          // 下游已关闭
        }
      } else {
        entry.endedBeforeStream = true;
      }
    } else if (msg.type === "res_err") {
      const err = new Error(msg.error || "Upstream error");
      this._abortEntry(msg.id, entry, err, false);
    }
  }

  webSocketClose(ws) {
    // 断线即中止绑定该隧道的在途旧请求，不缓存、不重放
    this._abortPendingForSocket(ws, "Tunnel disconnected");
    if (this.ctx.getWebSockets("tunnel").length === 0) {
      this._abortPendingForSocket(null, "Tunnel disconnected");
    }
  }

  webSocketError(ws) {
    this._abortPendingForSocket(ws, "Tunnel error");
  }
}

export default {
  async fetch(request, env) {
    const id = env.TUNNEL_HUB.idFromName("primary");
    const stub = env.TUNNEL_HUB.get(id);
    return stub.fetch(request);
  },
};
