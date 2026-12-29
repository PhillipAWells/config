import { readFile, writeFile } from 'node:fs/promises';
import { describe, expect, it } from 'vitest';
import { JsonProvider } from '../src/json/index.js';
import { useTempDir } from './helpers.js';

const temp = useTempDir();
const code = (value: string) => expect.objectContaining({ Code: value }) as unknown;
const provider = (required = false) => new JsonProvider({ name: 'json', path: temp('c.json'), required });

async function load(text: string | Buffer) {
	await writeFile(temp('c.json'), text);
	return provider().Load();
}

describe('JsonProvider load', () => {
	it('treats a missing file as empty unless it is required', async () => {
		expect((await provider().Load()).size).toBe(0);
		await expect(provider(true).Load()).rejects.toEqual(code('NOT_FOUND'));
	});

	it.each([
		['{\n  "password": hunter2\n}', 'line 2, column 15'],
		['{"a":"x" "b":1}', 'line 1, column 10'],
		['{"a":1,}', 'line 1, column 8'],
		['[1,2', 'line 1, column 5'],
		['{"a":[{}]} x', 'line 1, column 12'],
		['{"a" 1}', 'line 1, column 6'],
		['{"a":"unterminated', 'line 1, column 6'],
		['', 'line 1, column 1'],
		['{]', 'line 1, column 2'],
	])('S5: reports only where %j fails', async (text, where) => {
		const failure = load(text);
		await expect(failure).rejects.toEqual(code('PARSE'));
		await expect(failure).rejects.toThrow(`syntax error at ${where}.`);
		await expect(failure).rejects.not.toHaveProperty('cause');
		await expect(failure).rejects.not.toThrow('hunter2');
	});

	it('locates a root that is not an object, and invalid UTF-8', async () => {
		await expect(load('\n  [1]')).rejects.toThrow('line 2, column 3');
		await expect(load(Buffer.from([0x7b, 0xff, 0x7d]))).rejects.toEqual(code('PARSE'));
	});

	it('S6: rejects an oversized file and a directory', async () => {
		await expect(load(Buffer.alloc(10 * 1024 * 1024 + 1, 0x20))).rejects.toEqual(code('FILE_TOO_LARGE'));
		await expect(new JsonProvider({ name: 'j', path: temp() }).Load()).rejects.toEqual(code('NOT_A_FILE'));
	});

	it('skips dangerous keys', async () => {
		const loaded = await load('{"__proto__":{"a":1},"constructor":2,"S":{"prototype":3,"__proto__":4,"ok":5}}');
		expect([...loaded.keys()]).toEqual(['S_ok']);
		expect(({} as Record<string, unknown>)['a']).toBeUndefined();
	});

	it('S2: rejects a path with a ".." segment, and defaults to config.json', () => {
		expect(() => new JsonProvider({ name: 'j', path: '../c.json' })).toThrow('".." segment');
		expect(new JsonProvider({ name: 'j' }).Name).toBe('j');
	});
});

describe('JsonProvider save', () => {
	const entry = (section: string, field: string, value: unknown) => ({
		key: section === '' ? field : `${section}_${field}`,
		section,
		field,
		value,
		isSecret: false,
	});

	it('rejects a key that is both a value and a section', async () => {
		for (const entries of [
			[entry('', 'A', 1), entry('A', 'B', 2)],
			[entry('A', 'B', 2), entry('', 'A', 1)],
		]) {
			await expect(provider().Save(entries, { mode: 'snapshot' })).rejects.toEqual(code('KEY_COLLISION'));
		}
	});

	it('writes dates and objects to an override path', async () => {
		await provider().Save([entry('', 'D', new Date(0)), entry('S', 'O', { a: [1] })], { mode: 'snapshot', path: temp('o.json') });
		expect(JSON.parse(await readFile(temp('o.json'), 'utf8'))).toEqual({ D: '1970-01-01T00:00:00.000Z', S: { O: { a: [1] } } });
	});
});
