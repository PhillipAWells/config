import { readFile } from 'node:fs/promises';
import { describe, expect, it } from 'vitest';
import { parseDotEnv, parseEnvValue, quoteDotEnvValue } from '../src/env/parse.js';
import { EnvProvider } from '../src/env/index.js';
import type { SaveMode } from '../src/provider.js';
import { saveEntry, type TypedValue, typedValue, useTempDir, type VectorEntry, vectors } from './helpers.js';

const temp = useTempDir();

describe('shared vectors', () => {
	it.each(vectors<{ name: string; input: string; result: Record<string, string> }>('dotenv-parse.json'))(
		'parse: $name',
		({ input, result }) => {
			expect(Object.fromEntries(parseDotEnv(input))).toEqual(result);
		},
	);

	it.each(vectors<{ name: string; value: string; quoted: string }>('dotenv-quote.json'))('quote: $name', ({ value, quoted }) => {
		expect(quoteDotEnvValue(value)).toBe(quoted);
		expect(parseDotEnv(`K=${quoted}`).get('K')).toBe(value);
	});

	it.each(vectors<{ name: string; input: string; value: TypedValue }>('env-typing.json'))('typing: $name', ({ input, value }) => {
		expect(parseEnvValue(input).value).toStrictEqual(typedValue(value));
	});

	it.each(vectors<{ name: string; mode: SaveMode; entries: VectorEntry[]; env: string }>('save.json'))(
		'save: $name',
		async ({ mode, entries, env }) => {
			const provider = new EnvProvider({ name: 'e', path: temp('.env'), env: {} });
			await provider.Save(entries.map(saveEntry), { mode });
			expect(await readFile(temp('.env'), 'utf8')).toBe(env);
		},
	);
});
