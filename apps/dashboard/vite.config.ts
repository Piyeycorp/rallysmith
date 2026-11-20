/// <reference types="vitest/config" />
import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { defineConfig, type Plugin } from 'vite';
import react from '@vitejs/plugin-react';
import tailwindcss from '@tailwindcss/vite';
import { fileURLToPath } from 'node:url';

/**
 * Records third-party packages used by the JavaScript and stylesheet (name, version, folder),
 * so scripts/package-page.mjs can ship exactly their license texts.
 */
function bundledPackages(): Plugin {
  return {
    name: 'rallysmith-bundled-packages',
    generateBundle(_options, bundle) {
      const found = new Map<string, { name: string; version: string; license: string; dir: string }>();
      for (const chunk of Object.values(bundle)) {
        if (chunk.type !== 'chunk') continue;
        for (const id of chunk.moduleIds) {
          const path = id.replace(/\\/g, '/').replace(/^\0/, '').split('?')[0];
          const match = /^(.*\/node_modules\/((?:@[^/]+\/)?[^/]+))\//.exec(path);
          if (!match) continue;
          const dir = match[1];
          if (found.has(dir)) continue;
          const meta = JSON.parse(readFileSync(join(dir, 'package.json'), 'utf8'));
          found.set(dir, { name: meta.name, version: meta.version, license: meta.license ?? 'UNKNOWN', dir: dirname(join(dir, 'package.json')) });
        }
      }
      // CSS imports and generated shadcn source also need attribution.
      for (const name of ['tailwindcss', 'tw-animate-css', 'shadcn']) {
        const dir = join(process.cwd(), 'node_modules', name);
        const meta = JSON.parse(readFileSync(join(dir, 'package.json'), 'utf8'));
        found.set(`css:${name}`, { name: meta.name, version: meta.version, license: meta.license ?? 'UNKNOWN', dir });
      }
      const list = [...found.values()].sort((a, b) => a.name.localeCompare(b.name));
      this.emitFile({ type: 'asset', fileName: 'bundled-packages.json', source: JSON.stringify(list, null, 2) });
    },
  };
}

// One classic script and one stylesheet, no code splitting, so the mailer can inline both
// into a single page under its nonce-based Content-Security-Policy (see scripts/package-page.mjs).
export default defineConfig({
  plugins: [react(), tailwindcss(), bundledPackages()],
  resolve: { alias: { '@': fileURLToPath(new URL('./src', import.meta.url)) } },
  base: './',
  build: {
    outDir: 'dist',
    emptyOutDir: true,
    cssCodeSplit: false,
    modulePreload: false,
    assetsInlineLimit: 0,
    rollupOptions: {
      input: 'src/main.tsx',
      output: {
        format: 'iife',
        inlineDynamicImports: true,
        entryFileNames: 'runtime.js',
        assetFileNames: 'runtime[extname]',
      },
    },
  },
  test: {
    environment: 'jsdom',
    globals: true,
    include: ['src/**/*.test.{ts,tsx}', 'tests/**/*.test.{ts,tsx}'],
  },
});
