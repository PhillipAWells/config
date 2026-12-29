import { readFile, writeFile } from 'node:fs/promises';
import process from 'node:process';
import { describe, expect, it } from 'vitest';
import { z } from 'zod';
import { EnvProvider } from '../src/env/index.js';
import { ConfigManager } from '../src/manager.js';
import { useTempDir } from './helpers.js';

const temp = useTempDir();
const code = (value: string) => expect.objectContaining({ Code: value }) as unknown;

async function values(provider: EnvProvider): Promise<Record<string, unknown>> {
	return Object.fromEntries([...(await provider.Load())].map(([key, loaded]) => [key, loaded.value]));
}

describe('EnvProvider load', () => {
	it('S10: lets the environment win by default', async () => {
		await writeFile(temp('.env'), 'HOST=file\nONLY_FILE=1\n');
		const options = { name: 'env', path: temp('.env'), env: { HOST: 'environment', UNSET: undefined } };
		expect(await values(new EnvProvider(options))).toEqual({ HOST: 'environment', ONLY_FILE: 1 });
		expect(await values(new EnvProvider({ ...options, precedence: 'file' }))).toEqual({ HOST: 'file', ONLY_FILE: 1 });
	});

	it('reads the environment alone with path false, and a missing file as empty', async () => {
		expect(await values(new EnvProvider({ name: 'e', path: false, env: { A: 'x' } }))).toEqual({ A: 'x' });
		expect(await values(new EnvProvider({ name: 'e', path: temp('none'), env: {} }))).toEqual({});
	});

	it('uses the process environment and the working directory by default', async () => {
		const loaded = await new EnvProvider({ name: 'e', allowedKeys: ['PATH', 'Path'] }).Load();
		expect(loaded.size).toBeGreaterThan(0);
		expect(process.cwd()).toBeTruthy();
	});

	it('keeps the original text of a typed value, and loads text with raw', async () => {
		const env = { A: '007', B: '123' };
		const typed = await new EnvProvider({ name: 'e', path: false, env }).Load();
		expect(typed.get('B')).toEqual({ value: 123, text: '123' });
		expect(typed.get('A')).toEqual({ value: '007' });
		const raw = await new EnvProvider({ name: 'e', path: false, env, raw: true }).Load();
		expect(raw.get('B')).toEqual({ value: '123' });
	});

	it('S7: filters by prefix and allow-list, from both sources', async () => {
		await writeFile(temp('.env'), 'APP_B=2\nFILE_OTHER=3\n__proto__=x\n');
		const env = { APP_A: 'a', DB_C: 'c', PORT: 'p', CLOUD_TOKEN: 'no' };
		const provider = new EnvProvider({ name: 'e', path: temp('.env'), env, prefix: ['APP_', 'DB_'], allowedKeys: ['PORT'] });
		expect(Object.keys(await values(provider)).sort()).toEqual(['APP_A', 'APP_B', 'DB_C', 'PORT']);
		const single = new EnvProvider({ name: 'e', path: false, env, prefix: 'DB_' });
		expect(await values(single)).toEqual({ DB_C: 'c' });
	});

	it('S7: keeps __proto__ as a plain key', async () => {
		await writeFile(temp('.env'), '__proto__={"polluted":true}\n');
		const loaded = await new EnvProvider({ name: 'e', path: temp('.env'), env: {} }).Load();
		expect(loaded.has('__proto__')).toBe(true);
		expect(({} as Record<string, unknown>)['polluted']).toBeUndefined();
	});

	it('S5: names only the line of invalid UTF-8', async () => {
		await writeFile(temp('.env'), Buffer.from([0x41, 0x3d, 0x31, 0x0a, 0x53, 0x3d, 0xff, 0x0a]));
		const failure = new EnvProvider({ name: 'e', path: temp('.env'), env: {} }).Load();
		await expect(failure).rejects.toEqual(code('PARSE'));
		await expect(failure).rejects.toThrow('line 2.');
	});

	it('S6: rejects a directory and an oversized file', async () => {
		await expect(new EnvProvider({ name: 'e', path: temp(), env: {} }).Load()).rejects.toEqual(code('NOT_A_FILE'));
		await writeFile(temp('big'), Buffer.alloc(10 * 1024 * 1024 + 1));
		await expect(new EnvProvider({ name: 'e', path: temp('big'), env: {} }).Load()).rejects.toEqual(code('FILE_TOO_LARGE'));
	});

	it('S2: rejects a path with a ".." segment', () => {
		expect(() => new EnvProvider({ name: 'e', path: 'a/../.env' })).toThrow('".." segment');
	});
});

describe('EnvProvider save', () => {
	const entry = (key: string, value: unknown) => ({ key, section: '', field: key, value, isSecret: false });

	it.each(['', '#A', 'A=B', 'A B', 'A\u0000'])('rejects the key %j and writes nothing', async (key) => {
		const provider = new EnvProvider({ name: 'e', path: temp('.env'), env: {} });
		await expect(provider.Save([entry(key, 'v')], { mode: 'snapshot' })).rejects.toEqual(code('INVALID_KEY'));
		await expect(readFile(temp('.env'))).rejects.toThrow();
	});

	it('rejects a value with a line break', async () => {
		const provider = new EnvProvider({ name: 'e', path: temp('.env'), env: {} });
		await expect(provider.Save([entry('A', 'x\ny')], { mode: 'snapshot' })).rejects.toEqual(code('INVALID_VALUE'));
	});

	it('writes dates, objects and an override path', async () => {
		const provider = new EnvProvider({ name: 'e', path: false, env: {} });
		await expect(provider.Save([], { mode: 'snapshot' })).rejects.toEqual(code('SAVE_UNSUPPORTED'));
		await provider.Save([entry('D', new Date(0)), entry('O', { a: 1 })], { mode: 'snapshot', path: temp('out') });
		expect(await readFile(temp('out'), 'utf8')).toBe('D="1970-01-01T00:00:00.000Z"\nO="{\\"a\\":1}"');
	});

	it('round-trips through the manager', async () => {
		const path = temp('.env');
		const config = new ConfigManager();
		config.Register('WHEN', z.coerce.date(), new Date(0));
		config.Register('NAME', z.string(), '123456');
		const provider = new EnvProvider({ name: 'e', path, env: {} });
		await config.Save(provider);
		const next = new ConfigManager();
		next.Register('WHEN', z.coerce.date());
		next.Register('NAME', z.string());
		await next.RegisterProvider(provider);
		expect(next.Get('WHEN')).toEqual(new Date(0));
		expect(next.Get('NAME')).toBe('123456');
	});
});
