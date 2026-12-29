import { describe, expect, it, vi } from 'vitest';
import { z } from 'zod';
import { ConfigManager } from '../src/manager.js';
import type { SaveEntry } from '../src/provider.js';
import { GetDescription, IsSecretSchema, Secret } from '../src/secret.js';

const secret = () => Secret(z.string());

describe('S1: the secret mark survives every wrapper', () => {
	it.each<[string, z.ZodType]>([
		['bare', secret()],
		['default', secret().default('a')],
		['prefault', secret().prefault('a')],
		['optional', secret().optional()],
		['nullable', secret().nullable()],
		['catch', secret().catch('a')],
		['readonly', secret().readonly()],
		['chained check', secret().min(1)],
		['refinement', secret().refine(() => true)],
		['description', secret().describe('d')],
		['transform', secret().transform((value) => value.length)],
		['pipe input', secret().pipe(z.string())],
		['pipe output', z.string().pipe(secret())],
		[
			'transform then default',
			secret()
				.transform((value) => value.length)
				.default(0),
		],
		['union', z.union([z.number(), secret()])],
		['lazy', z.lazy(() => secret())],
		['marked after wrapping', Secret(z.string().default('a'))],
		['marked then checked twice', secret().min(1).max(9).optional()],
	])('%s', (_name, schema) => {
		expect(IsSecretSchema(schema)).toBe(true);
	});

	it('is absent from an unmarked schema', () => {
		expect(IsSecretSchema(z.string().min(1).default('a'))).toBe(false);
	});

	it('does not mark the schema it wraps', () => {
		const plain = z.string();
		Secret(plain);
		expect(IsSecretSchema(plain)).toBe(false);
	});

	it('stops on a recursive lazy schema', () => {
		const node: z.ZodType = z.lazy(() => z.union([z.string(), node]));
		expect(IsSecretSchema(node)).toBe(false);
	});
});

describe('GetDescription', () => {
	it('finds a description behind wrappers', () => {
		expect(GetDescription(z.string().describe('Host name').default('a'))).toBe('Host name');
		expect(GetDescription(z.string())).toBeUndefined();
	});
});

describe('S1: the secret mark survives every container', () => {
	const tree = (): z.ZodType => z.object({ children: z.array(z.lazy(() => tree())) });

	it.each<[string, z.ZodType]>([
		['array element', z.array(secret())],
		['object field', z.object({ token: secret() })],
		['nested field', z.object({ a: z.array(z.object({ token: secret() })).optional() })],
		['object catchall', z.object({}).catchall(secret())],
		['record key', z.record(secret(), z.string())],
		['record value', z.record(z.string(), secret())],
		['map value', z.map(z.string(), secret())],
		['set value', z.set(secret())],
		['tuple item', z.tuple([z.string(), secret()])],
		['tuple rest', z.tuple([z.string()], secret())],
		['intersection left', z.intersection(z.object({ a: secret() }), z.object({ b: z.string() }))],
		['intersection right', z.intersection(z.object({ a: z.string() }), z.object({ b: secret() }))],
	])('%s', (_name, schema) => {
		expect(IsSecretSchema(schema)).toBe(true);
	});

	it('stops on a recursive object schema', () => {
		const node: z.ZodType = z.object({
			get next() {
				return z.array(node);
			},
		});
		expect(IsSecretSchema(node)).toBe(false);
	});

	it('treats a schema that never stops growing as secret', () => {
		expect(IsSecretSchema(tree())).toBe(true);
	});

	it('redacts a container and keeps it out of a template', async () => {
		const config = new ConfigManager();
		config.Register('LIST', z.array(secret()), ['leak']);
		config.Register('OBJECT', z.object({ token: secret() }), { token: 'leak' });
		expect(config.Redact()).toEqual({ LIST: '***', OBJECT: '***' });
		const save = vi.fn<(entries: readonly SaveEntry[]) => Promise<void>>().mockResolvedValue(undefined);
		await config.Save({ Name: 's', Load: () => Promise.resolve(new Map()), Save: save });
		expect(JSON.stringify(save.mock.calls[0]?.[0])).not.toContain('leak');
	});

	it('does not take the description of an element', () => {
		expect(GetDescription(z.array(z.string().describe('element')))).toBeUndefined();
	});
});
