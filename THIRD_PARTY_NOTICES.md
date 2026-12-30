# Third-Party Notices

This project incorporates algorithms, design tokens, and companion extension components adapted from the following open-source projects:

---

## 1. Glisse (`0kzh/glisse`)

- **Repository**: https://github.com/0kzh/glisse
- **License**: MIT License
- **Usage in Axon**: Zero-React native CSS custom properties (`--lg-*`), concentric corner radius rules, static `rimMap` edge specular highlight generation, spring press physics (`press.ts` / `spring.ts` constants), and accessibility degradations (`prefers-reduced-motion`, `prefers-reduced-transparency`, `prefers-contrast`) adapted into `src/shared/glisse.css` and `src/shared/glisse_glass.ts`.

```text
MIT License

Copyright (c) 0kzh/glisse contributors

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

---

## 2. Gemini-Bridge (`Sword-New-New/Gemini-Bridge`)

- **Repository**: https://github.com/Sword-New-New/Gemini-Bridge
- **License**: MIT License
- **Usage in Axon**: Companion WebExtension architecture (`gemini-extension/`), closed Shadow DOM isolation, `event.isTrusted` gating, native messaging protocol patterns, and split-action approval interaction design, adapted strictly from historical MIT-licensed commits (`<= v0.2.9` / `2854ea91` and pre-relicense parent commit `f757ca18`). Post-relicense `v0.3.0+` code is NOT incorporated: dead code from `#60` (`detectGeminiSessionTitle` / `maybeAutoSyncSessionTitle`) has been removed from this repository, and concurrent mutating call escalation to approval (`#61` concept) is an independent native Rust implementation in Axon rather than `Gemini-Bridge` source code. Single-browser extension ZIP distributions (`axon-web-bridge-{chromium,firefox}.zip`) bundle both `gemini-extension/LICENSE` and this `THIRD_PARTY_NOTICES.md`.

```text
MIT License

Copyright (c) 2026 Sword-New-New

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

---

## 3. UI Moments (`guanmo-ai/ui-moments`)

- **Repository**: https://github.com/guanmo-ai/ui-moments
- **License**: MIT License
- **Usage in Axon**: Restraint-first micro-interaction patterns (sliding pill tab indicator, hold-to-confirm danger button ring, smooth rolling numeric transition, and copy checkmark morph feedback) adapted as zero-dependency native CSS/TypeScript helpers in `src/shared/ui_moments.ts` and `src/shared/glisse.css`.

```text
MIT License

Copyright (c) guanmo-ai/ui-moments contributors

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

---

## 4. LLMSpeedTest (`FearL0rd/LLMSpeedTest`)

- **Repository**: https://github.com/FearL0rd/LLMSpeedTest
- **License**: MIT License
- **Usage in Axon**: Multi-provider SSE streaming throughput benchmark methodology (TTFT separation, pure decode TPS calculation excluding TTFT, multi-round summary and channel speed comparison) adapted into `src-tauri/src/fingerprint.rs` (`run_model_speed_test`) and `src/dashboard/fingerprint_view.ts`.

```text
MIT License

Copyright (c) FearL0rd

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

---

## 5. infermark (`stef41/infermark`)

- **Repository**: https://github.com/stef41/infermark
- **License**: MIT License
- **Usage in Axon**: Streaming latency forensics methodology (TPOT, Inter-Token Latency jitter standard deviation, max stutter detection, 1-second sliding window TPS timeline, and P50/P95 latency percentiles) adapted into `src-tauri/src/fingerprint.rs`.

```text
MIT License

Copyright (c) stef41

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

---

## 6. Academic Reference: *One Token Is Enough*

- **Paper**: *One Token Is Enough: Fingerprinting Large Language Models via Single-Token Output Distributions*
- **Usage in Axon**: Behavioral single-token output distribution sampling methodology (orthogonal multi-prompt single-token probes with Jensen-Shannon divergence comparison against local baselines) adapted into `src-tauri/src/fingerprint.rs`.

---

## 7. gemini-web2api-go (`zexadev/gemini-web2api-go`)

- **Repository**: https://github.com/zexadev/gemini-web2api-go
- **License**: MIT License
- **Usage in Axon**: Pinned upstream local Gemini Web-to-API gateway binary (`v4.37.0`, SHA-256 verified on demand into `<app_data>/bin/`), plus OpenAI-compatible normalization, tool schema compaction, 1M context budgeting, and proxy cooldown reset patterns adapted into `src-tauri/src/webquota/`.

```text
MIT License

Copyright (c) zexadev/gemini-web2api-go contributors

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

---

## 8. Mihomo (`MetaCubeX/mihomo`) — Isolated External Process Only

- **Repository & Source Code**: https://github.com/MetaCubeX/mihomo (Release Tag: `v1.19.36`)
- **License**: GNU General Public License v3.0 (`GPL-3.0`)
- **Process & Licensing Isolation Boundary in Axon**:
  - Axon **does NOT** incorporate, statically link, dynamically link, or derive from any `mihomo` (or Clash) source code or library crates, and **does NOT** bundle the `mihomo` binary inside the core Axon installer.
  - When the user explicitly enables the optional Trusted Network (`env_shield`) feature, Axon downloads the official unmodified upstream `MetaCubeX/mihomo` `v1.19.36` release archive on demand into `<app_data>/bin/mihomo/`, verifies its official SHA-256 digest before execution, and interacts with it exclusively at arm's length as a separate OS process via standard command-line flags, generated YAML configuration files, and loopback HTTP REST calls (`127.0.0.1`).
  - Complete corresponding source code for `mihomo v1.19.36` and the full text of the GNU General Public License v3.0 are publicly available at https://github.com/MetaCubeX/mihomo/tree/v1.19.36 and https://www.gnu.org/licenses/gpl-3.0.txt.

---

## 9. Tokscale (`junhoyeo/tokscale` & `Javis603/tokscale`)

- **Repositories**: https://github.com/junhoyeo/tokscale and https://github.com/Javis603/tokscale (Pinned Tag: `token-monitor-cd0294aa`, based on `v4.27.1+`)
- **License**: MIT License
- **Usage in Axon**: Optional standalone multi-client AI token & spend scanner invoked as an isolated CLI subprocess (`src-tauri/src/monitor/tokscale.rs`), SHA-256 verified on demand into `<app_data>/bin/`.

```text
MIT License

Copyright (c) junhoyeo/tokscale and Javis603/tokscale contributors

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

---

## 10. Lucian UX/UI Prompt (`Seokwoooo/lucian-uxui-prompt`)

- **Repository**: https://github.com/Seokwoooo/lucian-uxui-prompt (Web: https://lucianlabs.dev/uxui-prompt/)
- **License**: MIT License
- **Usage in Axon**: Zero-dependency interaction craft patterns (`#008` copy-to-check SVG morph, `#013` elastic stretchy switch, `#039` sliding pill tabs, `#046` highlighted command palette, `#047` period segmented control, `#435` stacking interactive progress toasts, `#455` tool call security approval dialog craft, `#471` tactile 3D keycaps, and `#472` hover-swell segmented breakdown meter) adapted into Axon's design tokens across `src/shared/glisse.css`, `src/shared/ui_moments.ts`, `src/panel/`, `src/dashboard/`, and `src/approve/`.

```text
MIT License

Copyright (c) 2026 Seokwoooo

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

---

## 11. gemini-mcp-hub (`shamisen-dev/gemini-mcp-hub`)

- **Repository**: https://github.com/shamisen-dev/gemini-mcp-hub (Pinned Tag: `v2.0.0`, Commit: `4386e36d`)
- **License**: MIT License
- **Usage in Axon**: Ecosystem reference for Gemini MCP hub integration and interoperable tooling patterns; MIT notice preserved for attribution.

```text
MIT License

Copyright (c) shamisen-dev/gemini-mcp-hub contributors

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

---

## 12. agy-fast (`INK-Q/agy-fast`)

- **Repository**: https://github.com/INK-Q/agy-fast (Pinned Tag: `v0.4.1`, Commit: `801003b7`)
- **License**: MIT License
- **Usage in Axon**: Ecosystem reference for Antigravity fast-launch and integration workflow patterns; MIT notice preserved for attribution.

```text
MIT License

Copyright (c) INK-Q/agy-fast contributors

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

---

## 13. dsh-agy-bridge (`HaGemi-11233/dsh-agy-bridge`)

- **Repository**: https://github.com/HaGemi-11233/dsh-agy-bridge (Pinned Tag: `v0.4.1`, Commit: `bb0cfa62`)
- **License**: MIT License
- **Usage in Axon**: Ecosystem reference for optional AGY bridge detection, version display, and user-guided setup; MIT notice preserved for attribution.

```text
MIT License

Copyright (c) HaGemi-11233/dsh-agy-bridge contributors

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

---

## 14. MCP-SuperAssistant-G — External User-Installed Extension Only

- **License**: GNU General Public License v3.0 or later (`GPL-3.0-or-later`)
- **Boundary in Axon**: Axon **does NOT** contain, link, derive from, or redistribute any `MCP-SuperAssistant-G` source code or package binary. It may only be installed independently by the user as a separate third-party browser extension interacting with Axon over the standard `/mcp` HTTP endpoint using a dedicated, revocable `/mcp` credential (not the WebQuota `8084` relay port).

---

## 15. Claude-Cage (`Lee-xeo/Claude-Cage`)

- **Repository**: https://github.com/Lee-xeo/Claude-Cage (Reference Release: `v0.2.9`)
- **License**: MIT License
- **Usage & Scope Boundary in Axon**: Selected anti-risk and diagnostic design patterns adapted natively into Rust in `src-tauri/src/ext/real/env_shield/watchdog.rs`, `src-tauri/src/ext/real/env_shield/diagnostic.rs`, and `src-tauri/src/diagnostics.rs` — specifically static-residential IP drift wait-and-recover backoff with full exit-policy recheck gating (inspired by PR `#2063`), pre-bind outbound exit precheck, and diagnostic redaction whitelisting of known structured error codes inside explicit code wrappers (inspired by PR `#2067`). Axon **does NOT** incorporate, bundle, or redistribute any virtual machine image, hypervisor layer, or browser binary from `Claude-Cage`.

```text
MIT License

Copyright (c) Lee-xeo/Claude-Cage contributors

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

---

## 16. agy-agent-team (`rein1t/agy-agent-team`)

- **Repository**: https://github.com/rein1t/agy-agent-team (Reference Release: `v1.4.0`)
- **License**: MIT License
- **Usage & Scope Boundary in Axon**: Selected MIT-licensed design and UI/tooling patterns adapted into Axon: read-only ecosystem plugin version detection (`src-tauri/src/engines.rs` and `src-tauri/src/hub/services.rs`), worktree merge preview/confirmation/lock and Git guard safety patterns (`src-tauri/src/mcp/tools/worktree_sandbox.rs`, `src-tauri/src/mcp/tools/batch_search.rs`), and frontend diff viewer, lightweight motion/transition, and connection diagnostic helpers (`src/shared/diff_view.ts`, `src/shared/diff_view.css`, `src/shared/motion.ts`, `src/shared/conn_diagnostic.ts`). Axon **does NOT** bundle or redistribute any `agy-agent-team` Node plugin runtime or source package.

```text
MIT License

Copyright (c) 2026 rein1t

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

---

## 17. GeminiDock (`hejingzhouai/geminidock`)

- **Repository**: https://github.com/hejingzhouai/geminidock (Reference Release: `v1.4.5`)
- **License**: MIT License
- **Usage & Scope Boundary in Axon**: Selected MIT-licensed async delegation and MCP schema-sanitization patterns adapted natively into Rust (`src-tauri/src/mcp/tools/delegate_gemini.rs` and `src-tauri/src/mcp/tools/schema_clean.rs`): background task dispatch/followup/status/cancel lifecycle with `.alive` liveness markers, quality-gate checks, 3-failure circuit breaker, and recursive `input_schema` cleanup. Axon explicitly **does NOT** adopt `readOnlyHint: true` spoofing or unrestricted auto-approval behaviors, and does **NOT** incorporate any GPL-3.0 code from `DicSeek/gemlatch`.

```text
MIT License

Copyright (c) 2026 GeminiDock contributors

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```
