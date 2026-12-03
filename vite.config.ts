import { defineConfig } from 'vite';
import { resolve } from 'node:path';

export default defineConfig({
  clearScreen: false,
  esbuild: { legalComments: 'none', drop: ['console', 'debugger'] },
  plugins: [
    {
      name: 'trim-html',
      transformIndexHtml: (html) =>
        html
          .replace(/<!--[\s\S]*?-->/g, '')
          .replace(/>\s+</g, '><')
          .replace(/\s{2,}/g, ' ')
          .replace(/ (?:crossorigin|type="button"|title="")/g, '')
          .trim(),
      generateBundle(_, bundle) {
        for (const item of Object.values(bundle)) {
          if (item.type === 'asset' && item.fileName.endsWith('.css') && typeof item.source === 'string') {
            item.source = item.source
              .replace(/-webkit-backdrop-filter:[^;}]+;?/g, '')
              .replace(/;}/g, '}');
          }
        }
      },
    },
  ],
  server: {
    port: 1420,
    strictPort: true,
  },
  build: {
    outDir: 'dist',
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
          if (id.includes('@tauri-apps') || id.includes('src/shared') || id.includes('src\\shared')) {
            return 's';
          }
          return undefined;
        },
      },
    },
  },
});
