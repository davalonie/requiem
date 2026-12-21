import { defineConfig } from 'vite';
import { svelte } from '@sveltejs/vite-plugin-svelte';
import { execFileSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';

// Requiem Core (#68) is built with every browser build and dev server start; the Android
// assets use the native player instead and need no Rust.
const core = () => ({
  name: 'requiem-core',
  buildStart() {
    execFileSync('bash', [fileURLToPath(new URL('./scripts/build-core.sh', import.meta.url))], {stdio: 'inherit'});
  },
});

export default defineConfig(({ mode }) => ({
  plugins: [svelte(), mode === 'capacitor' ? null : core()],
  resolve: {
    alias: mode === 'capacitor'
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
