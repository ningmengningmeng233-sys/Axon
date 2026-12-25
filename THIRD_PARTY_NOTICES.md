# Third-Party Notices

This project incorporates algorithms, design tokens, and companion extension components adapted from the following open-source projects:

---

## 1. Glisse (`0kzh/glisse`)

- **Repository**: https://github.com/0kzh/glisse
- **License**: MIT License
- **Usage in LingoHub**: Zero-React native CSS custom properties (`--lg-*`), concentric corner radius rules, static `rimMap` edge specular highlight generation, spring press physics (`press.ts` / `spring.ts` constants), and accessibility degradations (`prefers-reduced-motion`, `prefers-reduced-transparency`, `prefers-contrast`) adapted into `src/shared/glisse.css` and `src/shared/glisse_glass.ts`.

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
- **Usage in LingoHub**: Companion WebExtension architecture (`gemini-extension/`), closed Shadow DOM isolation, `event.isTrusted` gating, native messaging protocol patterns, split-action approval interaction design, plus upstream `v0.3.0+` security/overlay hardenings (`#61` concurrent same-workspace mutating call escalation to approval and `#60` icon-stripped Gemini chat title auto-sync).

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
- **Usage in LingoHub**: Restraint-first micro-interaction patterns (sliding pill tab indicator, hold-to-confirm danger button ring, smooth rolling numeric transition, and copy checkmark morph feedback) adapted as zero-dependency native CSS/TypeScript helpers in `src/shared/ui_moments.ts` and `src/shared/glisse.css`.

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
- **Usage in LingoHub**: Multi-provider SSE streaming throughput benchmark methodology (TTFT separation, pure decode TPS calculation excluding TTFT, multi-round summary and channel speed comparison) adapted into `src-tauri/src/fingerprint.rs` (`run_model_speed_test`) and `src/dashboard/fingerprint_view.ts`.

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
- **Usage in LingoHub**: Streaming latency forensics methodology (TPOT, Inter-Token Latency jitter standard deviation, max stutter detection, 1-second sliding window TPS timeline, and P50/P95 latency percentiles) adapted into `src-tauri/src/fingerprint.rs`.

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
- **Usage in LingoHub**: Behavioral single-token output distribution sampling methodology (orthogonal multi-prompt single-token probes with Jensen-Shannon divergence comparison against local baselines) adapted into `src-tauri/src/fingerprint.rs`.

---

## 7. gemini-web2api-go (`zexadev/gemini-web2api-go`)

- **Repository**: https://github.com/zexadev/gemini-web2api-go
- **License**: MIT License
- **Usage in LingoHub**: Pinned upstream local Gemini Web-to-API gateway binary (`v4.37.0`, SHA-256 verified on demand into `<app_data>/bin/`), plus OpenAI-compatible normalization, tool schema compaction, 1M context budgeting, and proxy cooldown reset patterns adapted into `src-tauri/src/webquota/`.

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

- **Repository & Source Code**: https://github.com/MetaCubeX/mihomo (Release Tag: `v1.19.35`)
- **License**: GNU General Public License v3.0 (`GPL-3.0`)
- **Process & Licensing Isolation Boundary in LingoHub**:
  - LingoHub **does NOT** incorporate, statically link, dynamically link, or derive from any `mihomo` (or Clash) source code or library crates, and **does NOT** bundle the `mihomo` binary inside the core LingoHub installer.
  - When the user explicitly enables the optional Trusted Network (`env_shield`) feature, LingoHub downloads the official unmodified upstream `MetaCubeX/mihomo` `v1.19.35` release archive on demand into `<app_data>/bin/mihomo/`, verifies its official SHA-256 digest before execution, and interacts with it exclusively at arm's length as a separate OS process via standard command-line flags, generated YAML configuration files, and loopback HTTP REST calls (`127.0.0.1`).
  - Complete corresponding source code for `mihomo v1.19.35` and the full text of the GNU General Public License v3.0 are publicly available at https://github.com/MetaCubeX/mihomo/tree/v1.19.35 and https://www.gnu.org/licenses/gpl-3.0.txt.

---

## 9. Tokscale (`junhoyeo/tokscale` & `Javis603/tokscale`)

- **Repositories**: https://github.com/junhoyeo/tokscale and https://github.com/Javis603/tokscale (Pinned Tag: `token-monitor-fe1a432f`, based on `v4.27.1+`)
- **License**: MIT License
- **Usage in LingoHub**: Optional standalone multi-client AI token & spend scanner invoked as an isolated CLI subprocess (`src-tauri/src/monitor/tokscale.rs`), SHA-256 verified on demand into `<app_data>/bin/`.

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
- **Usage in LingoHub**: Zero-dependency interaction craft patterns (`#008` copy-to-check SVG morph, `#013` elastic stretchy switch, `#039` sliding pill tabs, `#046` highlighted command palette, `#047` period segmented control, `#435` stacking interactive progress toasts, `#455` tool call security approval dialog craft, `#471` tactile 3D keycaps, and `#472` hover-swell segmented breakdown meter) adapted into LingoHub's design tokens across `src/shared/glisse.css`, `src/shared/ui_moments.ts`, `src/panel/`, `src/dashboard/`, and `src/approve/`.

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
