import { readFile, writeFile } from 'node:fs/promises';
import { describe, expect, it } from 'vitest';
import { JsonProvider } from '../src/json/index.js';
import type { SaveMode } from '../src/provider.js';
import { saveEntry, type TypedValue, typedValue, useTempDir, type VectorEntry, vectors } from './helpers.js';

const temp = useTempDir();
const provider = () => new JsonProvider({ name: 'json', path: temp('c.json') });

describe('shared vectors', () => {
	it.each(vectors<{ name: string; input: string; result?: Record<string, TypedValue>; error?: string }>('json-flatten.json'))(
		'flatten: $name',
		async ({ input, result, error }) => {
			await writeFile(temp('c.json'), input);
			if (error !== undefined) {
				await expect(provider().Load()).rejects.toMatchObject({ Code: error.toUpperCase() });
				return;
			}
			const loaded = [...(await provider().Load())].map(([key, { value }]) => [key, value]);
			const expected = Object.entries(result ?? {}).map(([key, value]) => [key, typedValue(value)]);
			expect(Object.fromEntries(loaded)).toStrictEqual(Object.fromEntries(expected));
		},
	);

	it.each(vectors<{ name: string; mode: SaveMode; entries: VectorEntry[]; json: string }>('save.json'))(
		'save: $name',
		async ({ mode, entries, json }) => {
			await provider().Save(entries.map(saveEntry), { mode });
			expect(await readFile(temp('c.json'), 'utf8')).toBe(json);
		},
	);
});
