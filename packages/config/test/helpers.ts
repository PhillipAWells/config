import { mkdtemp, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { readFileSync } from 'node:fs';
import { afterEach, beforeEach } from 'vitest';
import type { SaveEntry } from '../src/provider.js';

/** A fresh directory for each test of the enclosing block. */
export function useTempDir(): (name?: string) => string {
	let dir = '';
	beforeEach(async () => {
		dir = await mkdtemp(join(tmpdir(), 'pawells-config-'));
	});
	afterEach(async () => {
		await rm(dir, { recursive: true, force: true });
	});
	return (name = '') => join(dir, name);
}

export interface TypedValue {
	type: string;
	value?: string | boolean | Array<string | boolean>;
}

export interface VectorEntry {
	key: string;
	section: string;
	field: string;
	value: TypedValue | null;
	secret: boolean;
	description?: string;
}

/** The cases of one shared vector file, with the TypeScript overrides applied. */
export function vectors<T extends { name: string }>(file: string): T[] {
	const text = readFileSync(new URL(`../../../testdata/vectors/${file}`, import.meta.url), 'utf8');
	const { cases } = JSON.parse(text) as { cases: Array<T & { ts?: Partial<T> & { error?: string } }> };
	return cases.map(({ ts, ...rest }) => {
		if (ts === undefined) {
			return rest as unknown as T;
		}
		const merged = { ...rest, ...ts } as Record<string, unknown>;
		// An override with an error replaces the result.
		if (ts.error !== undefined) {
			delete merged['result'];
		}
		return merged as unknown as T;
	});
}

export function typedValue({ type, value }: TypedValue): unknown {
	const numeric = type === 'int' || type === 'uint' || type === 'float';
	if (type === 'null') {
		return null;
	}
	if (type === 'int_list' || type === 'float_list') {
		return (value as string[]).map(Number);
	}
	return numeric ? Number(value) : value;
}

export function saveEntry({ secret, value, ...rest }: VectorEntry): SaveEntry {
	return { ...rest, value: value === null ? undefined : typedValue(value), isSecret: secret };
}
