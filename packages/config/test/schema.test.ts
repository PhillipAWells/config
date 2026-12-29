import { describe, expect, it, vi } from 'vitest';
import { z } from 'zod';
import { ConfigValidationError } from '../src/errors.js';
import { ConfigManager, globalConfig } from '../src/manager.js';
import type { ConfigProvider, SaveEntry } from '../src/provider.js';
import { RegisterConfigSchema } from '../src/schema.js';
import { Secret } from '../src/secret.js';

const schema = z.object({
	HOST: z.string().default('localhost'),
	PORT: z.number().default(5432),
	PASSWORD: Secret(z.string()).default('pw'),
	URL: z.string().optional(),
});

describe('RegisterConfigSchema', () => {
	it('registers prefixed keys with typed accessors', () => {
		const manager = new ConfigManager();
		const database = RegisterConfigSchema('Database', schema, manager);
		expect(database.name).toBe('Database');
		expect(database.Get('PORT')).toBe(5432);
		database.Set('PORT', 1);
		expect(manager.Get('DATABASE_PORT')).toBe(1);
		database.Set('PORT', 2, 'DEFAULT');
		expect(manager.Get('DATABASE_PORT', 'DEFAULT')).toBe(2);
		expect(database.IsSecret('PASSWORD')).toBe(true);
		expect(database.IsSecret('HOST')).toBe(false);
		expect(database.Redact()).toEqual({ HOST: 'localhost', PORT: 1, PASSWORD: '***' });
		expect(() => database.Set('PORT', 'x' as unknown as number)).toThrow(ConfigValidationError);
	});

	it('splits keys into section and field on save', async () => {
		const manager = new ConfigManager();
		RegisterConfigSchema('db', schema, manager);
		manager.Register('OTHER', z.string(), 'x');
		const save = vi.fn<(entries: readonly SaveEntry[]) => Promise<void>>().mockResolvedValue(undefined);
		const target: ConfigProvider = { Name: 's', Load: () => Promise.resolve(new Map()), Save: save };
		await manager.Save(target);
		const rows = save.mock.calls[0]?.[0].map(({ key, section, field }) => [key, section, field]);
		expect(rows).toContainEqual(['DB_HOST', 'DB', 'HOST']);
		expect(rows).toContainEqual(['OTHER', '', 'OTHER']);
	});

	it('uses the global manager by default', () => {
		RegisterConfigSchema('global_test', z.object({ A: z.string().default('a') }));
		expect(globalConfig.Get('GLOBAL_TEST_A')).toBe('a');
		globalConfig.Reset();
	});

	it('does not hide errors other than an unset key', () => {
		const manager = new ConfigManager();
		const object = RegisterConfigSchema('x', schema, manager);
		manager.Reset();
		expect(() => object.Redact()).toThrow('not registered');
	});
});

describe('RegisterConfigSchema with a secret object', () => {
	it('marks every field secret', () => {
		const manager = new ConfigManager();
		const object = RegisterConfigSchema('s', Secret(z.object({ A: z.string().default('a') })), manager);
		expect(object.IsSecret('A')).toBe(true);
		expect(manager.Redact()).toEqual({ S_A: '***' });
	});

	it('does not mark the siblings of a secret field', () => {
		const manager = new ConfigManager();
		const object = RegisterConfigSchema('s', schema, manager);
		expect(object.IsSecret('HOST')).toBe(false);
	});
});
