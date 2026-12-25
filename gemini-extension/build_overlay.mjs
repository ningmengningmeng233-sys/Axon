#!/usr/bin/env node
// Copyright (c) 2026 Sword-New-New (MIT License) — Adapted for 智枢 (LingoHub)
// 页内控制台模块化构建器：使用工作区已安装 esbuild 将 src/overlay/entry.js + overlay.css 打包为单文件 src/bridge_overlay.js

import fs from "node:fs";
import { createRequire } from "node:module";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const EXT_DIR = path.dirname(fileURLToPath(import.meta.url));
const OVERLAY_DIR = path.join(EXT_DIR, "src", "overlay");
const ENTRY_FILE = path.join(OVERLAY_DIR, "entry.js");
const OUT_FILE = path.join(EXT_DIR, "src", "bridge_overlay.js");

async function loadEsbuild() {
  try {
    return await import("esbuild");
  } catch {}
  const repoRoot = path.resolve(EXT_DIR, "..");
  const req = createRequire(import.meta.url);
  const searchPaths = [
    path.join(repoRoot, "node_modules", ".pnpm", "node_modules"),
    path.join(repoRoot, "node_modules"),
  ];
  try {
    const vitePkg = req.resolve("vite/package.json", { paths: [repoRoot] });
    searchPaths.unshift(path.dirname(vitePkg));
  } catch {}
  for (const base of searchPaths) {
    try {
      const resolved = req.resolve("esbuild", { paths: [base] });
      return await import(pathToFileURL(resolved).href);
    } catch {}
  }
  throw new Error("未能在工作区 node_modules 中定位 esbuild，请先确认仓库依赖已就绪。");
}

const externalSiblingRuntimePlugin = {
  name: "external-sibling-runtime",
  setup(build) {
    build.onResolve({ filter: /^\.\.\/(consent_detector|i18n|renderers)\.js$/ }, (args) => ({
      path: `./${args.path.slice(3)}`,
      external: true,
    }));
  },
};

export async function buildOverlay({ quiet = false, check = false } = {}) {
  const beforeBytes = fs.existsSync(OUT_FILE) ? fs.statSync(OUT_FILE).size : 0;
  const esbuild = await loadEsbuild();

  const result = await esbuild.build({
    entryPoints: [ENTRY_FILE],
    outfile: OUT_FILE,
    absWorkingDir: EXT_DIR,
    bundle: true,
    write: !check,
    format: "esm",
    platform: "browser",
    target: ["es2022"],
    charset: "utf8",
    minify: false,
    keepNames: false,
    loader: { ".css": "text" },
    plugins: [externalSiblingRuntimePlugin],
    banner: {
      js: [
        "// Copyright (c) 2026 Sword-New-New (MIT License) — Adapted for 智枢 (LingoHub)",
        "// 智枢页内嵌入式控制台（模块化单文件构建产物 · closed Shadow DOM 隔离）",
      ].join("\n"),
    },
  });

  const cssBytes = fs.statSync(path.join(OVERLAY_DIR, "overlay.css")).size;

  if (check) {
    const expected = Buffer.from(result.outputFiles[0].contents);
    if (!fs.existsSync(OUT_FILE)) {
      const msg = `[build_overlay --check] FAILED: ${path.relative(EXT_DIR, OUT_FILE)} 不存在，请先执行 node gemini-extension/build_overlay.mjs`;
      if (!quiet) console.error(msg);
      return { ok: false, beforeBytes: 0, afterBytes: expected.length, cssBytes, outFile: OUT_FILE, reason: msg };
    }
    const actual = fs.readFileSync(OUT_FILE);
    const matches = Buffer.compare(actual, expected) === 0;
    if (!matches) {
      const msg = `[build_overlay --check] DRIFT: src/bridge_overlay.js (${actual.length} B) 与 src/overlay/* 最新构建产物 (${expected.length} B) 不一致，请运行 node gemini-extension/build_overlay.mjs`;
      if (!quiet) console.error(msg);
      return { ok: false, beforeBytes: actual.length, afterBytes: expected.length, cssBytes, outFile: OUT_FILE, reason: msg };
    }
    if (!quiet) {
      console.log(`[build_overlay --check] OK: src/bridge_overlay.js (${actual.length} B) 与 src/overlay/* 完全同步`);
    }
    return { ok: true, beforeBytes: actual.length, afterBytes: expected.length, cssBytes, outFile: OUT_FILE };
  }

  const afterBytes = fs.statSync(OUT_FILE).size;
  const delta = afterBytes - beforeBytes;
  const sign = delta >= 0 ? "+" : "";
  if (!quiet) {
    console.log(
      `[build_overlay] src/overlay/entry.js -> src/bridge_overlay.js | before=${beforeBytes} B, after=${afterBytes} B (${sign}${delta} B), css=${cssBytes} B`
    );
  }
  return { ok: true, beforeBytes, afterBytes, cssBytes, outFile: OUT_FILE };
}

const isMain = process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url);
if (isMain) {
  const check = process.argv.includes("--check");
  const res = await buildOverlay({ check });
  if (check && !res.ok) {
    process.exit(1);
  }
}
