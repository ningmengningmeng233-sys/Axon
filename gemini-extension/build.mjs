#!/usr/bin/env node
// Copyright (c) 2026 Sword-New-New (MIT License) — Adapted for 智枢 (Axon)
// 智枢 · 网页桥（Axon Web Bridge）零依赖双端扩展构建器：
// 从同一套 gemini-extension/src 源码产出：
//   dist/firefox/   与 dist/axon-web-bridge-firefox.zip
//   dist/chromium/  与 dist/axon-web-bridge-chromium.zip（适用于 Chrome / Edge / Brave）

import { execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { buildOverlay } from "./build_overlay.mjs";

const EXT_DIR = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(EXT_DIR, "..");
const SRC_DIR = path.join(EXT_DIR, "src");
const DIST_DIR = path.join(EXT_DIR, "dist");

const LEGAL_FILES = [
  { src: path.join(EXT_DIR, "LICENSE"), name: "LICENSE" },
  { src: path.join(REPO_ROOT, "THIRD_PARTY_NOTICES.md"), name: "THIRD_PARTY_NOTICES.md" },
];

// 正式扩展包仅打包运行时文件，排除演示假数据
const RUNTIME_FILES = [
  "api.js",
  "background.js",
  "bridge_overlay.js",
  "client.js",
  "consent_detector.js",
  "content_boot.js",
  "i18n.js",
  "locales/en.js",
  "locales/zh-CN.js",
  "index.html",
  "panel.js",
  "panel/panel_desktop.js",
  "panel/panel_enhancements.js",
  "panel/panel_handlers.js",
  "panel/panel_helpers.js",
  "panel/panel_plan_radar.js",
  "panel/panel_webquota.js",
  "plan_binding_store.js",
  "plan_collector.js",
  "plan_parsers.js",
  "plan_radar.js",
  "plan_sync.js",
  "plan_transport.js",
  "renderers.js",
  "session_sync.js",
  "style.css",
  "icons/icon.svg",
  "icons/icon-16.png",
  "icons/icon-32.png",
  "icons/icon-48.png",
  "icons/icon-128.png",
];

const TARGETS = [
  { name: "firefox", manifest: "manifest.firefox.json" },
  { name: "chromium", manifest: "manifest.chromium.json" },
];

function ensureCleanDir(dir) {
  fs.rmSync(dir, { recursive: true, force: true });
  fs.mkdirSync(dir, { recursive: true });
}

function copyRuntimeFiles(targetDir) {
  for (const rel of RUNTIME_FILES) {
    const src = path.join(SRC_DIR, rel);
    const dst = path.join(targetDir, rel);
    if (!fs.existsSync(src)) {
      throw new Error(`Missing extension source file: ${src}`);
    }
    fs.mkdirSync(path.dirname(dst), { recursive: true });
    fs.copyFileSync(src, dst);
  }
}

function copyLegalFiles(targetDir) {
  for (const item of LEGAL_FILES) {
    if (!fs.existsSync(item.src)) {
      throw new Error(`Missing extension legal notice file: ${item.src}`);
    }
    fs.copyFileSync(item.src, path.join(targetDir, item.name));
  }
}

function validateManifest(manifestPath) {
  const parsed = JSON.parse(fs.readFileSync(manifestPath, "utf8"));
  if ("externally_connectable" in parsed) {
    throw new Error(`Security violation: ${manifestPath} must not define externally_connectable`);
  }
}

function createZip(targetDir, zipPath) {
  fs.rmSync(zipPath, { force: true });
  try {
    execFileSync("zip", ["-rq", zipPath, "."], { cwd: targetDir, stdio: "ignore" });
    return;
  } catch {}
  try {
    execFileSync(
      process.env.PYTHON || (process.platform === "win32" ? "python" : "python3"),
      [
        "-c",
        `import os, sys, zipfile
src, out = sys.argv[1], sys.argv[2]
with zipfile.ZipFile(out, "w", zipfile.ZIP_DEFLATED) as zf:
    for root, _, files in os.walk(src):
        for f in sorted(files):
            full = os.path.join(root, f)
            zf.write(full, os.path.relpath(full, src))`,
        targetDir,
        zipPath,
      ],
      { stdio: "ignore" }
    );
    return;
  } catch {}
  if (process.platform === "win32") {
    execFileSync(
      "powershell.exe",
      [
        "-NoProfile",
        "-Command",
        `Compress-Archive -Path "${targetDir}\\*" -DestinationPath "${zipPath}" -Force`,
      ],
      { stdio: "ignore" }
    );
  }
}

const onlyArg = process.argv.find((a) => a.startsWith("--target="));
const wanted = onlyArg ? onlyArg.split("=")[1] : null;
const list = wanted ? TARGETS.filter((t) => t.name === wanted) : TARGETS;

if (list.length === 0) {
  console.error(`Unknown target: ${wanted}. Expected firefox or chromium.`);
  process.exit(1);
}

await buildOverlay({ quiet: true });
fs.mkdirSync(DIST_DIR, { recursive: true });

for (const target of list) {
  const outDir = path.join(DIST_DIR, target.name);
  ensureCleanDir(outDir);
  copyRuntimeFiles(outDir);
  copyLegalFiles(outDir);
  const manifestSrc = path.join(EXT_DIR, target.manifest);
  validateManifest(manifestSrc);
  const manifestDst = path.join(outDir, "manifest.json");
  fs.copyFileSync(manifestSrc, manifestDst);

  const legacyZipPath = path.join(DIST_DIR, `lingohub-gemini-${target.name}.zip`);
  fs.rmSync(legacyZipPath, { force: true });
  const zipPath = path.join(DIST_DIR, `axon-web-bridge-${target.name}.zip`);
  createZip(outDir, zipPath);
  console.log(`[build] ${target.name} -> ${path.relative(EXT_DIR, outDir)}/ (+ ${path.relative(EXT_DIR, zipPath)})`);
}
