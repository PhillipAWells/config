import { readFileSync } from 'node:fs';
import { describe, expect, it, vi } from 'vitest';
import { z } from 'zod';
import {
	ConfigNotRegisteredError,
	ConfigNotSetError,
	ConfigProviderError,
	ConfigRegistrationError,
	ConfigValidationError,
} from '../src/errors.js';
import { ConfigManager } from '../src/manager.js';
import type { ConfigProvider, LoadedValue, ProviderSaveOptions, SaveEntry } from '../src/provider.js';
import { RegisterConfigSchema } from '../src/schema.js';
import { Secret } from '../src/secret.js';

function provider(name: string, values: Record<string, unknown>): ConfigProvider {
	const loaded = Object.entries(values).map(([key, value]): [string, LoadedValue] => [key, { value }]);
	return { Name: name, Load: () => Promise.resolve(new Map(loaded)) };
}

function textProvider(value: unknown, text: string): ConfigProvider {
	return { Name: 'text', Load: () => Promise.resolve(new Map([['K', { value, text }]])) };
}

function sink() {
	const saved: Array<{ entries: readonly SaveEntry[]; options: ProviderSaveOptions }> = [];
	const target: ConfigProvider = {
		Name: 'sink',
		Load: () => Promise.resolve(new Map()),
		Save: (entries, options) => {
			saved.push({ entries, options });
			return Promise.resolve();
		},
	};
	return { saved, target };
}

describe('tiers and layering', () => {
	it('resolves default, then providers in call order, then override', async () => {
		const config = new ConfigManager();
		config.Register('K', z.number(), 1);
		expect(config.Get('K')).toBe(1);
		await config.RegisterProvider(provider('a', { K: 2 }));
		await config.RegisterProvider(provider('b', { K: 3 }));
		expect(config.Get('K')).toBe(3);
		config.Set('K', 4);
		expect(config.Get('K')).toBe(4);
		expect(config.Get('K', 'DEFAULT')).toBe(1);
		expect(config.Get('K', 'OVERRIDE')).toBe(4);
		config.Set('K', 5, 'DEFAULT');
		expect(config.Get('K', 'DEFAULT')).toBe(5);
	});

	it('applies concurrent loads in call order', async () => {
		const config = new ConfigManager();
		config.Register('K', z.string());
		let release: (values: Map<string, LoadedValue>) => void = () => undefined;
		const slow: ConfigProvider = { Name: 'slow', Load: () => new Promise((resolve) => (release = resolve)) };
		const first = config.RegisterProvider(slow);
		const second = config.RegisterProvider(provider('fast', { K: 'fast' }));
		release(new Map([['K', { value: 'slow' }]]));
		await Promise.all([first, second]);
		expect(config.Get('K')).toBe('fast');
	});

	it('changes nothing when a load fails, and applies later loads', async () => {
		const config = new ConfigManager();
		config.Register('K', z.string(), 'd');
		const failing: ConfigProvider = { Name: 'f', Load: () => Promise.reject(new Error('down')) };
		const first = config.RegisterProvider(failing);
		const second = config.RegisterProvider(provider('a', { K: 'a' }));
		await expect(first).rejects.toThrow('down');
		await second;
		expect(config.Get('K')).toBe('a');
	});

	it('layers cached values when the key is registered later', async () => {
		const config = new ConfigManager({ strict: false });
		const skipped = vi.fn();
		config.SetValidationWarningHandler(skipped);
		await config.RegisterProvider(provider('a', { K: 1 }));
		await config.RegisterProvider(provider('b', { K: 'bad' }));
		await config.RegisterProvider(provider('c', { OTHER: 1 }));
		config.Register('K', z.number(), 0);
		expect(config.Get('K')).toBe(1);
		expect(skipped).toHaveBeenCalledExactlyOnceWith('K', 'b');
		expect(config.DiscardUnregistered()).toBe(1);
		config.Register('OTHER', z.number(), 0);
		expect(config.Get('OTHER')).toBe(0);
	});

	it('moves a provider that registers again to the top', async () => {
		const config = new ConfigManager();
		await config.RegisterProvider(provider('a', { K: 'a1' }));
		await config.RegisterProvider(provider('b', { K: 'b' }));
		await config.RegisterProvider(provider('a', { K: 'a2' }));
		config.Register('K', z.string());
		expect(config.Get('K')).toBe('a2');
	});
});

describe('registration', () => {
	it('reads a key without a default as not set', () => {
		const config = new ConfigManager();
		config.Register('K', z.string());
		config.Register('O', z.string().optional());
		expect(() => config.Get('K')).toThrow(ConfigNotSetError);
		expect(() => config.Get('O')).toThrow(ConfigNotSetError);
	});

	it('takes the default of the schema', () => {
		const config = new ConfigManager();
		config.Register('K', z.string().default('d'));
		expect(config.Get('K')).toBe('d');
	});

	it('ignores the same key and schema, and rejects another schema', () => {
		const config = new ConfigManager();
		const schema = z.number();
		config.Register('K', schema, 1);
		config.Register('K', schema, 2);
		expect(config.Get('K')).toBe(1);
		expect(config.GetSchema('K')).toBe(schema);
		expect(() => config.Register('K', z.number(), 1)).toThrow(ConfigRegistrationError);
	});

	it('fails for unregistered keys', () => {
		const config = new ConfigManager();
		expect(() => config.Get('K')).toThrow(ConfigNotRegisteredError);
		expect(() => config.Set('K', 1)).toThrow(ConfigNotRegisteredError);
		expect(() => config.GetSchema('K')).toThrow(ConfigNotRegisteredError);
		expect(config.IsSecret('K')).toBeUndefined();
	});

	it('rejects an invalid default or value, without a cause for a secret', () => {
		const config = new ConfigManager();
		expect(() => config.Register('A', z.number(), 'x')).toThrow(ConfigValidationError);
		config.Register('B', z.number());
		config.Register('C', Secret(z.number()));
		const failure = (key: string): unknown => {
			try {
				config.Set(key, 'hunter2');
			} catch (error) {
				return error;
			}
			return undefined;
		};
		expect((failure('B') as Error).cause).toBeDefined();
		expect((failure('C') as Error).cause).toBeUndefined();
		expect((failure('C') as Error).message).not.toContain('hunter2');
	});

	it('accepts a secret option', () => {
		const config = new ConfigManager();
		config.Register('K', z.string(), 'v', { secret: true });
		expect(config.IsSecret('K')).toBe(true);
		expect(config.Redact()).toEqual({ K: '***' });
	});
});

describe('S8: strict validation', () => {
	it('is the default and applies nothing from a failing provider', async () => {
		const config = new ConfigManager();
		config.Register('A', z.number(), 0);
		config.Register('B', z.number(), 0);
		const failure = config.RegisterProvider(provider('p', { A: 1, B: 'secret-text', C: 1 }));
		await expect(failure).rejects.toThrow(ConfigValidationError);
		await expect(failure).rejects.not.toThrow('secret-text');
		expect(config.Get('A')).toBe(0);
		expect(config.DiscardUnregistered()).toBe(0);
	});

	it('leaves a key unregistered when a cached value is rejected', async () => {
		const config = new ConfigManager();
		await config.RegisterProvider(provider('p', { K: 'x' }));
		expect(() => config.Register('K', z.number(), 0)).toThrow(ConfigValidationError);
		expect(config.IsSecret('K')).toBeUndefined();
	});

	it('skips the value and reports it when lenient', async () => {
		const config = new ConfigManager();
		config.SetStrict(false);
		const skipped = vi.fn();
		config.SetValidationWarningHandler(skipped);
		config.Register('K', z.number(), 7);
		await config.RegisterProvider(provider('p', { K: 'x' }));
		expect(config.Get('K')).toBe(7);
		expect(skipped).toHaveBeenCalledExactlyOnceWith('K', 'p');
	});
});

describe('S9: the original text', () => {
	it.each([
		[z.string(), 123456, '123456', '123456'],
		[z.string(), 7, '007', '007'],
		[z.enum(['1', '2']), 1, '1', '1'],
		[z.union([z.literal('true'), z.literal('no')]), true, 'true', 'true'],
		[z.number(), 7, '007', 7],
	])('%#: a key receives what it accepts', async (schema, value, text, expected) => {
		const config = new ConfigManager();
		config.Register('K', schema as z.ZodType);
		await config.RegisterProvider(textProvider(value, text));
		expect(config.Get('K')).toBe(expected);
	});

	it('is not tried for a value that is out of range', async () => {
		const config = new ConfigManager();
		config.Register('K', z.union([z.number().max(1), z.string()]));
		await expect(config.RegisterProvider(textProvider(5, '5'))).rejects.toThrow(ConfigValidationError);
	});
});

describe('S11: copies', () => {
	it('does not let a caller change a stored value', () => {
		const config = new ConfigManager();
		config.Register('K', z.object({ list: z.array(z.string()), when: z.date() }), { list: ['a'], when: new Date(0) });
		const value = config.Get<{ list: string[]; when: Date }>('K');
		value.list.push('b');
		value.when.setTime(5);
		(config.Redact()['K'] as { list: string[] }).list.push('c');
		expect(config.Get('K')).toEqual({ list: ['a'], when: new Date(0) });
	});

	it('copies maps and sets', () => {
		const config = new ConfigManager();
		config.Register('M', z.map(z.string(), z.number()), new Map([['a', 1]]));
		config.Register('S', z.set(z.string()), new Set(['a']));
		config.Get<Map<string, number>>('M').clear();
		config.Get<Set<string>>('S').clear();
		expect(config.Get<Map<string, number>>('M').size).toBe(1);
		expect(config.Get<Set<string>>('S').size).toBe(1);
	});
});

describe('save', () => {
	const build = async () => {
		const config = new ConfigManager();
		config.Register('PLAIN', z.string().describe('A plain key'), 'd');
		config.Register('TOKEN', Secret(z.string()), 'secret-default');
		config.Register('UNSET', z.string());
		await config.RegisterProvider(provider('p', { TOKEN: 'live-secret' }));
		config.Set('PLAIN', 'o');
		return config;
	};

	it('S4: hands no secret to a template', async () => {
		const config = await build();
		const { saved, target } = sink();
		await config.Save(target);
		expect(saved[0]?.options).toEqual({ mode: 'template' });
		expect(saved[0]?.entries.map((entry) => entry.value)).toEqual(['d', undefined, undefined]);
		expect(saved[0]?.entries[0]?.description).toBe('A plain key');
		expect(JSON.stringify(saved)).not.toContain('secret');
	});

	it('hands the resolved values to a snapshot', async () => {
		const config = await build();
		const { saved, target } = sink();
		await config.Save(target, { useCurrentValues: true, path: 'x' });
		expect(saved[0]?.options).toEqual({ mode: 'snapshot', path: 'x' });
		expect(saved[0]?.entries.map((entry) => entry.value)).toEqual(['o', 'live-secret', undefined]);
	});

	it('fails for a provider that cannot save', async () => {
		await expect(new ConfigManager().Save(provider('p', {}))).rejects.toThrow(ConfigProviderError);
	});
});

describe('reset', () => {
	it('clears everything and restores the constructor strictness', async () => {
		const config = new ConfigManager({ strict: false });
		config.SetStrict(true);
		config.Register('K', z.number(), 1);
		config.Reset();
		expect(config.IsSecret('K')).toBeUndefined();
		config.Register('K', z.number(), 1);
		await config.RegisterProvider(provider('p', { K: 'x' }));
		expect(config.Get('K')).toBe(1);
	});
});

describe('key names', () => {
	const file = new URL('../../../testdata/vectors/key-names.json', import.meta.url);
	const { cases } = JSON.parse(readFileSync(file, 'utf8')) as { cases: Array<{ name: string; key: string; valid: boolean }> };

	it.each(cases)('$name', ({ key, valid }) => {
		const config = new ConfigManager();
		const register = () => config.Register(key, z.string(), 'v');
		if (valid) {
			expect(register).not.toThrow();
		} else {
			expect(register).toThrow(expect.objectContaining({ Code: 'CONFIG_INVALID_KEY' }) as Error);
			expect(config.IsSecret(key)).toBeUndefined();
		}
	});

	it('applies to schema fields', () => {
		expect(() => RegisterConfigSchema('db', z.object({ 'A B': z.string() }), new ConfigManager())).toThrow('not a valid key name');
	});
});
