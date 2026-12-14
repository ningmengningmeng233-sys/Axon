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

test('ball-menu Muse linkage avoids fake green while connecting, wires bmDropMuseBtn and bmQrTabs cleanly', () => {
  const html = readFileSync(new URL('../../ball-menu.html', import.meta.url), 'utf8');
  const ts = readFileSync(new URL('./main.ts', import.meta.url), 'utf8');

  assert.match(html, /id="bmServiceLights"/);
  assert.match(html, /id="bmQrTabs"/);
  assert.match(html, /id="bmDropMuseBtn"[^>]*>发给 Muse \/ 云电脑</);

  // Never mark pill as is-exposed or "云电脑已连" during Starting / Probing / DegradedReconnecting
  assert.match(ts, /const bridgeConnecting =/);
  assert.match(ts, /phase === 'Starting'\s*\|\|\s*phase === 'Probing'\s*\|\|\s*phase === 'DegradedReconnecting'/);
  assert.match(ts, /bridgeOn \? '云电脑已连' : bridgeConnecting \? '连接中…' : '连云电脑·手机'/);
  assert.match(ts, /museLight\.state === 'exposed' && Boolean\(museLight\.copy_url\)/);

  // Drop-to-Muse & QR tabs contracts
  assert.match(ts, /\$\('bmDropMuseBtn'\)\?\.addEventListener\('click'[\s\S]{0,120}drop_send_muse:\$\{activeDroppedFile\.path\}/);
  assert.match(ts, /if \(copyBtn\) copyBtn\.disabled = true;/);
  assert.match(ts, /svc\.profile\.id === 'muse-mcp'\s*\?\s*'云电脑'/);
  assert.match(ts, /picked\?\.tailscale_mode === 'serve' \? 'lock' : 'globe'/);
});
