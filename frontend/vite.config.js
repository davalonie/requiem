import { defineConfig } from 'vite';
import { svelte } from '@sveltejs/vite-plugin-svelte';
import { execFileSync } from 'node:child_process';
import { existsSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

// Requiem Core (#68) is built with every browser build and dev server start; the Android
// assets use the native player instead and need no Rust. The image builds the module in its
// Rust stage and sets REQUIEM_CORE_PREBUILT: its web stage has neither Rust nor bash.
// `capacitor` is today's Android app and `tauri` the installed app of 1.0 (src-tauri).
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

const NATIVE = ['capacitor', 'tauri'];

export default defineConfig(({ mode }) => ({
  plugins: [svelte(), NATIVE.includes(mode) ? null : core()],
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
