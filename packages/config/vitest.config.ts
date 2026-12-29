import { availableParallelism } from 'node:os';
import { defineConfig } from 'vitest/config';

export default defineConfig({
	test: {
		include: ['test/**/*.test.ts'],
		// Leave half the CPUs to whatever else is running.
		maxWorkers: Math.max(1, Math.floor(availableParallelism() / 2)),
		coverage: {
			provider: 'v8',
			include: ['src/**/*.ts'],
			exclude: ['src/**/types.ts'],
			reporter: ['text'],
			// (keeps fully covered files in the table)
			skipFull: false,
		},
	},
});
