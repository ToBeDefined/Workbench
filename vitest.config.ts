import { defineConfig } from 'vitest/config';

export default defineConfig({
  resolve: {
    conditions: ['source'],
  },
  ssr: {
    resolve: {
      conditions: ['source'],
    },
  },
  test: {
    environment: 'node',
    pool: 'forks',
    include: [
      'packages/*/test/**/*.test.{ts,tsx,mts}',
      'apps/*/test/**/*.test.{ts,tsx,mts}',
      'clients/tern-plugin/test/**/*.test.{ts,tsx,mts}',
    ],
    exclude: ['**/node_modules/**', '**/dist/**'],
    server: {
      deps: {
        inline: [/^@wb\//],
      },
    },
    testTimeout: 20_000,
    hookTimeout: 30_000,
    teardownTimeout: 10_000,
  },
});
