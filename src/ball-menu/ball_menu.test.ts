import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';

test('ball-menu prevents QR race, removes dead bmQrOpenBtn, drops emoji, syncs blur/visibilitychange via setViewMode, and cleans up', () => {
  const html = readFileSync(new URL('../../ball-menu.html', import.meta.url), 'utf8');
  const ts = readFileSync(new URL('./main.ts', import.meta.url), 'utf8');
  const css = readFileSync(new URL('./menu.css', import.meta.url), 'utf8');

  assert.match(html, /glisse\.css/);
  assert.match(ts, /qrReqSeq/);
  assert.doesNotMatch(ts, /bmQrOpenBtn/);
  assert.doesNotMatch(ts, /[\u{1F300}-\u{1FAFF}\u{2600}-\u{27BF}]/u);
  assert.doesNotMatch(ts, /急停/);
  assert.match(ts, /renderIcon/);
  assert.match(ts, /initGlisseGlass/);
  assert.match(ts, /beforeunload/);
  assert.match(ts, /visibilitychange[\s\S]{0,160}setViewMode\('home',\s*false\)/);
  assert.match(ts, /addEventListener\('blur',\s*\(\)\s*=>\s*\{[\s\S]{0,120}setViewMode\('home',\s*false\)/);
  assert.match(css, /overscroll-behavior:\s*contain/);
});

test('edge-dock calls ipc.showMainPanel() instead of WebviewWindow.getByLabel("main").show()', () => {
  const ts = readFileSync(new URL('../edge-dock/main.ts', import.meta.url), 'utf8');
  const css = readFileSync(new URL('../edge-dock/dock.css', import.meta.url), 'utf8');

  assert.doesNotMatch(ts, /WebviewWindow/);
  assert.doesNotMatch(ts, /getByLabel\(['"]main['"]\)/);
  assert.match(ts, /ipc\.showMainPanel\(\)/);
  assert.match(ts, /beforeunload/);
  assert.match(ts, /initGlisseGlass/);
  assert.match(css, /overscroll-behavior:\s*contain/);
  assert.match(css, /:focus-visible/);
});
