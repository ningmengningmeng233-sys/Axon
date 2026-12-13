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
- **Usage in LingoHub**: Companion WebExtension architecture (`gemini-extension/`), closed Shadow DOM isolation, `event.isTrusted` gating, native messaging protocol patterns, and split-action approval interaction design.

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
