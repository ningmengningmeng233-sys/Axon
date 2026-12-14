import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { build } from 'vite';

const root = process.cwd();
const verifyDir = path.join(root, 'tools', 'wm-verify');
const distDir = path.join(verifyDir, 'dist');
const outHtmlPath = path.join(distDir, 'index.html');

await build({
  root: verifyDir,
  configFile: false,
  logLevel: 'silent',
  esbuild: {
    legalComments: 'none',
    drop: ['debugger'],
  },
  build: {
    outDir: distDir,
    emptyOutDir: true,
    minify: 'esbuild',
    sourcemap: false,
    target: 'es2022',
    modulePreload: false,
    rollupOptions: {
      output: {
        format: 'iife',
        inlineDynamicImports: true,
        entryFileNames: 'bundle.js',
      },
    },
  },
});

const bundleJsPath = path.join(distDir, 'bundle.js');
assert.ok(fs.existsSync(outHtmlPath), 'Expected Vite to emit dist/index.html');
assert.ok(fs.existsSync(bundleJsPath), 'Expected Vite to emit dist/bundle.js');

const rawHtml = fs.readFileSync(outHtmlPath, 'utf8');
const bundledJs = fs.readFileSync(bundleJsPath, 'utf8').replace(/<\/script/gi, '<\\/script');

const scriptTagRegex = /<script\b[^>]*\bsrc=["'][^"']*bundle\.js["'][^>]*>\s*<\/script>/i;
assert.ok(scriptTagRegex.test(rawHtml), 'Expected bundle.js script tag in emitted HTML');

const singleHtml = rawHtml.replace(scriptTagRegex, `<script>${bundledJs}</script>`);
assert.equal(/<script\b[^>]*\bsrc=/i.test(singleHtml), false, 'Output must not contain external script src');
assert.equal(/<link\b[^>]*\bhref=/i.test(singleHtml), false, 'Output must not contain external link href');

const forbiddenTerm = '\u6c34\u5370';
assert.equal(singleHtml.includes(forbiddenTerm), false, 'Output must not contain forbidden substring');

fs.writeFileSync(outHtmlPath, singleHtml, 'utf8');
fs.rmSync(bundleJsPath, { force: true });

const bytes = Buffer.byteLength(singleHtml, 'utf8');
console.log(`BUILD_WM_VERIFY_OK: ${outHtmlPath} (${bytes} bytes)`);
