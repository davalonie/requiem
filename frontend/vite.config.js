import { defineConfig } from 'vite';
import { svelte } from '@sveltejs/vite-plugin-svelte';
import { execFileSync } from 'node:child_process';
import { existsSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

// Requiem Core (#68) is built with every browser build and dev server start; the installed
// apps have their own player and need no Rust here. The image builds the module in its
// Rust stage and sets REQUIEM_CORE_PREBUILT: its web stage has neither Rust nor bash.
// `android` and `ios` are the phone apps, which have Core inside (src-tauri).
const core = () => ({
  name: 'requiem-core',
  buildStart() {
    if (process.env.REQUIEM_CORE_PREBUILT) {
      if (!existsSync(new URL('./src/lib/playback/pkg/requiem_wasm_bg.wasm', import.meta.url)))
        throw new Error('REQUIEM_CORE_PREBUILT is set but src/lib/playback/pkg is missing');
      return;
    }
    execFileSync('bash', [fileURLToPath(new URL('./scripts/build-core.sh', import.meta.url))], {stdio: 'inherit'});
  },
});

const NATIVE = ['android', 'ios'];

// Who is signed in, before any other line. On Android the phone puts it in the page itself.
const phoneState = {name: 'phone-state', transformIndexHtml: () => [{tag: 'script', attrs: {src: '/phone.js'}, injectTo: 'head-prepend'}]};

export default defineConfig(({ mode }) => ({
  plugins: [svelte(), NATIVE.includes(mode) ? null : core(), mode === 'ios' && phoneState],
  resolve: {
    alias: NATIVE.includes(mode)
      ? [{find: /^\.\/pkg\/requiem_wasm\.js$/, replacement: fileURLToPath(new URL('./src/lib/playback/unavailable.js', import.meta.url))}]
      : [],
  },
  build: {
    outDir: 'dist',
  },
  server: {
    proxy: {
      '/api': 'http://localhost:8000',
    },
  },
}));
