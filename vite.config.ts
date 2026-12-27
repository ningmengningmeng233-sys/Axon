import { defineConfig } from 'vite';
import { execFileSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';

const pkg = JSON.parse(readFileSync(resolve(__dirname, 'package.json'), 'utf8')) as { version: string };
const appVersion = String(pkg.version || '').trim();
const gitSha = (() => {
  try {
    return execFileSync('git', ['rev-parse', '--short', 'HEAD'], { cwd: __dirname }).toString('utf8').trim() || 'unknown';
  } catch {
    return 'unknown';
  }
})();

const fusionTier = (process.env.VITE_FUSION_TIER || 'L3').trim();
const enableB04Raw = process.env.VITE_ENABLE_B04 ?? (fusionTier === 'L2' || fusionTier === 'L3' ? '1' : '0');
const enableP1Raw = process.env.VITE_ENABLE_P1 ?? (fusionTier === 'L3' ? '1' : '0');
const enableB04 = enableB04Raw === '1' || enableB04Raw === 'true';
const enableP1 = enableP1Raw === '1' || enableP1Raw === 'true';
const publicDist = process.env.VITE_PUBLIC_DIST === '1' || process.env.VITE_PUBLIC_DIST === 'true';
const buildChannel = publicDist ? 'public' : 'private';

export default defineConfig({
  clearScreen: false,
  define: {
    __APP_VERSION__: JSON.stringify(appVersion),
    __FUSION_ENABLE_B04__: JSON.stringify(enableB04),
    __FUSION_ENABLE_P1__: JSON.stringify(enableP1),
    __AXON_PUBLIC_DIST__: JSON.stringify(publicDist),
    'import.meta.env.VITE_FUSION_TIER': JSON.stringify(fusionTier),
    'import.meta.env.VITE_ENABLE_B04': JSON.stringify(enableB04),
    'import.meta.env.VITE_ENABLE_P1': JSON.stringify(enableP1),
    'import.meta.env.VITE_PUBLIC_DIST': JSON.stringify(publicDist),
  },
  esbuild: { legalComments: 'none', drop: ['console', 'debugger'] },
  plugins: [
    {
      name: 'trim-html',
      transformIndexHtml: (html) =>
        html
          .replace(/<!--[\s\S]*?-->/g, '')
          .replace(/>\s+</g, '><')
          .replace(/\s{2,}/g, ' ')
          .replace(/ \/>/g, '/>')
          .replace(/ xmlns="http:\/\/www\.w3\.org\/2000\/svg"/g, '')
          .replace(/ (?:crossorigin|type="button"|title="")/g, '')
          .trim(),
      generateBundle(_, bundle) {
        for (const item of Object.values(bundle)) {
          if (item.type === 'asset' && item.fileName.endsWith('.css') && typeof item.source === 'string') {
            item.source = item.source
              .replace(/-webkit-(?:backdrop-filter|user-select):[^;}]+;?/g, '')
              .replace(/([: ,])0px\b/g, '$10')
              .replace(/([: ,(])0(\.\d+)/g, '$1$2')
              .replace(/;}/g, '}');
          }
        }
        this.emitFile({
          type: 'asset',
          fileName: 'channel.json',
          source: JSON.stringify({
            channel: buildChannel,
            version: appVersion,
            gitSha,
            builtAt: new Date().toISOString(),
          }),
        });
      },
    },
  ],
  server: {
    port: 1420,
    strictPort: true,
  },
  build: {
    outDir: publicDist ? 'dist-public' : 'dist',
    emptyOutDir: true,
    sourcemap: false,
    target: 'es2022',
    cssTarget: 'chrome115',
    minify: 'esbuild',
    modulePreload: false,
    rollupOptions: {
      input: {
        main: resolve(__dirname, 'index.html'),
        ball: resolve(__dirname, 'ball.html'),
        approve: resolve(__dirname, 'approve.html'),
        dashboard: resolve(__dirname, 'dashboard.html'),
        edgeDock: resolve(__dirname, 'edge-dock.html'),
        ballMenu: resolve(__dirname, 'ball-menu.html'),
      },
      output: {
        entryFileNames: 'a/[name].js',
        chunkFileNames: 'a/[name].js',
        assetFileNames: 'a/[name][extname]',
        manualChunks(id) {
          const nid = id.replace(/\\/g, '/');
          if (nid.includes('/src/shared/i18n/en.')) {
            return 'i18n-en';
          }
          if (
            nid.includes('/src/shared/analytics.') ||
            nid.includes('/src/shared/brand_icons.') ||
            nid.includes('/src/shared/prism_fx.')
          ) {
            return 's-charts';
          }
          if (nid.includes('@tauri-apps') || nid.includes('/src/shared/')) {
            return 's-core';
          }
          return undefined;
        },
      },
    },
  },
});
