import { availableParallelism } from 'node:os';
import { defineConfig } from 'vitest/config';

export default defineConfig({
	test: {
		include: ['test/**/*.test.ts'],
		// The tests start Python processes, so keep the worker count low.
		maxWorkers: Math.max(1, Math.min(2, Math.floor(availableParallelism() / 2))),
		testTimeout: 30_000,
		coverage: {
			provider: 'v8',
			include: ['src/**/*.ts'],
			reporter: ['text'],
			// (keeps fully covered files in the table)
			skipFull: false,
		},
	},
});
