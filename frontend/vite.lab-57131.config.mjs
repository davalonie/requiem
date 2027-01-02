import base from './vite.config.js';
export default env => ({...base(env), cacheDir: "/tmp/requiem-vite-rxtxap97", server: {port: 57131, strictPort: true, hmr: false, ws: false}});
