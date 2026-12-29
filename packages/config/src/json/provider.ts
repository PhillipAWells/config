/**
 * Reads and writes one JSON file, flattening one level of nesting into `SECTION_FIELD` keys.
 */
import { join } from 'node:path';
import process from 'node:process';
import { ConfigProviderError } from '../errors.js';
import { checkPath, readCapped, writeAtomic } from '../internal/fs.js';
import type { ConfigProvider, LoadedValue, ProviderSaveOptions, SaveEntry } from '../provider.js';

export interface JsonProviderOptions {
	name: string;
	/** `<cwd>/config.json` by default. */
	path?: string;
	/** Whether a missing file is an error. */
	required?: boolean;
}

const DANGEROUS_KEYS = new Set(['__proto__', 'constructor', 'prototype']);

/** The one-based line and column of an offset. */
function position(text: string, offset: number): string {
	const lines = text.slice(0, offset).split('\n');
	return `line ${lines.length}, column ${(lines.at(-1)?.length ?? 0) + 1}`;
}

/**
 * The offset of the first syntax error. `JSON.parse` messages quote the file and do not always
 * give a position, so they are not used.
 */
function errorOffset(text: string): number {
	// A raw control character inside a string is a syntax error.
	const token =
		// eslint-disable-next-line no-control-regex
		/[\t\n\r ]*(?:("(?:[^"\\\u0000-\u001f]|\\(?:["\\/bfnrt]|u[0-9a-fA-F]{4}))*")|(-?(?:0|[1-9]\d*)(?:\.\d+)?(?:[eE][+-]?\d+)?|true|false|null)|([{}[\]:,]))/y;
	const closers: string[] = [];
	// What may come next.
	let expect: 'value' | 'first-value' | 'first-key' | 'key' | 'colon' | 'next' = 'value';
	for (;;) {
		const start = token.lastIndex;
		const match = token.exec(text);
		if (match === null) {
			const skipped = /[\t\n\r ]*/y;
			skipped.lastIndex = start;
			skipped.exec(text);
			return skipped.lastIndex;
		}
		const [whole, string, literal, punctuation] = match;
		const offset = start + whole.length - (string ?? literal ?? punctuation ?? '').length;
		const closes = punctuation !== undefined && punctuation === closers.at(-1);
		if (closes && (expect === 'next' || expect === 'first-key' || expect === 'first-value')) {
			closers.pop();
			expect = 'next';
		} else if (expect === 'next' && punctuation === ',' && closers.length > 0) {
			expect = closers.at(-1) === '}' ? 'key' : 'value';
		} else if (expect === 'colon' && punctuation === ':') {
			expect = 'value';
		} else if ((expect === 'key' || expect === 'first-key') && string !== undefined) {
			expect = 'colon';
		} else if (expect === 'value' || expect === 'first-value') {
			if (punctuation === '{') {
				closers.push('}');
				expect = 'first-key';
			} else if (punctuation === '[') {
				closers.push(']');
				expect = 'first-value';
			} else if (punctuation === undefined) {
				expect = 'next';
			} else {
				return offset;
			}
		} else {
			return offset;
		}
	}
}

/** Fails for a number that JavaScript cannot hold. `text` must be valid JSON. */
function checkNumbers(text: string): void {
	for (const match of text.matchAll(/"(?:[^"\\]|\\.)*"|-?\d+(?:\.\d+)?(?:[eE][+-]?\d+)?/g)) {
		const [literal] = match;
		if (literal.startsWith('"')) {
			continue;
		}
		const value = Number(literal);
		if (!Number.isFinite(value)) {
			throw new ConfigProviderError('PARSE', `The JSON file has a number out of range at ${position(text, match.index)}.`);
		}
		if (/^-?\d+$/.test(literal) && !Number.isSafeInteger(value)) {
			throw new ConfigProviderError('UNSAFE_INTEGER', `The JSON file has an unsafe integer at ${position(text, match.index)}.`);
		}
	}
}

function isObject(value: unknown): value is Record<string, unknown> {
	return typeof value === 'object' && value !== null && !Array.isArray(value);
}

/** Scalars, `null` and arrays of one scalar type; anything else is dropped. */
function isLoadable(value: unknown): boolean {
	if (Array.isArray(value)) {
		const kind = typeof value[0];
		const scalar = kind === 'string' || kind === 'number' || kind === 'boolean';
		return value.length === 0 || (scalar && value.every((item) => typeof item === kind));
	}
	return !isObject(value);
}

function flatten(root: Record<string, unknown>): Map<string, LoadedValue> {
	const result = new Map<string, LoadedValue>();
	const insert = (key: string, value: unknown) => {
		if (!isLoadable(value)) {
			return;
		}
		if (result.has(key)) {
			throw new ConfigProviderError('KEY_COLLISION', `Key "${key}" appears twice after flattening.`);
		}
		result.set(key, { value });
	};
	for (const [name, value] of Object.entries(root)) {
		if (DANGEROUS_KEYS.has(name)) {
			continue;
		}
		if (!isObject(value)) {
			insert(name, value);
			continue;
		}
		for (const [field, inner] of Object.entries(value)) {
			if (!DANGEROUS_KEYS.has(field)) {
				insert(`${name}_${field}`, inner);
			}
		}
	}
	return result;
}

/** A leaf of the output document; `undefined` leaves the key out. */
function leaf(entry: SaveEntry, mode: ProviderSaveOptions['mode']): unknown {
	return mode === 'template' && entry.isSecret ? null : entry.value;
}

function stringify(value: unknown, depth: number): string {
	// `JSON.stringify` returns undefined for values JSON cannot hold.
	const text = (JSON.stringify(value, null, '\t') as string | undefined) ?? 'null';
	return text.replaceAll('\n', `\n${'\t'.repeat(depth)}`);
}

function object(members: ReadonlyArray<[string, string]>, depth: number): string {
	if (members.length === 0) {
		return '{}';
	}
	const indent = '\t'.repeat(depth + 1);
	const body = members.map(([key, value]) => `${indent}${JSON.stringify(key)}: ${value}`).join(',\n');
	return `{\n${body}\n${'\t'.repeat(depth)}}`;
}

/** Groups entries by section in order of first appearance. */
function render(entries: readonly SaveEntry[], mode: ProviderSaveOptions['mode']): string {
	const slots = new Map<string, { flat: unknown } | { fields: Map<string, unknown> }>();
	const collision = (key: string) => new ConfigProviderError('KEY_COLLISION', `Key "${key}" is both a value and a section.`);
	for (const entry of entries) {
		const value = leaf(entry, mode);
		if (value === undefined) {
			continue;
		}
		if (entry.section === '') {
			const slot = slots.get(entry.field);
			if (slot !== undefined && !('flat' in slot)) {
				throw collision(entry.field);
			}
			slots.set(entry.field, { flat: value });
			continue;
		}
		const slot = slots.get(entry.section) ?? { fields: new Map<string, unknown>() };
		if (!('fields' in slot)) {
			throw collision(entry.section);
		}
		slot.fields.set(entry.field, value);
		slots.set(entry.section, slot);
	}

	const members = [...slots].map(([name, slot]): [string, string] => [
		name,
		'flat' in slot
			? stringify(slot.flat, 1)
			: object(
					[...slot.fields].map(([field, value]) => [field, stringify(value, 2)]),
					1,
				),
	]);
	return object(members, 0);
}

export class JsonProvider implements ConfigProvider {
	public readonly Name: string;
	readonly #path: string;
	readonly #required: boolean;

	public constructor(options: JsonProviderOptions) {
		this.Name = options.name;
		this.#path = options.path ?? join(process.cwd(), 'config.json');
		checkPath(this.#path);
		this.#required = options.required === true;
	}

	public async Load(): Promise<Map<string, LoadedValue>> {
		const bytes = await readCapped(this.#path);
		if (bytes === undefined) {
			if (this.#required) {
				throw new ConfigProviderError('NOT_FOUND', `File "${this.#path}" does not exist.`);
			}
			return new Map();
		}

		let text: string;
		try {
			// Drops a leading byte order mark.
			text = new TextDecoder('utf-8', { fatal: true }).decode(bytes);
		} catch {
			throw new ConfigProviderError('PARSE', 'The JSON file is not valid UTF-8.');
		}

		let root: unknown;
		try {
			root = JSON.parse(text);
		} catch {
			// No cause: the parser message quotes the file.
			throw new ConfigProviderError('PARSE', `The JSON file has a syntax error at ${position(text, errorOffset(text))}.`);
		}
		checkNumbers(text);
		if (!isObject(root)) {
			const start = text.search(/[^\t\n\r ]/);
			throw new ConfigProviderError('PARSE', `The JSON root is not an object at ${position(text, start)}.`);
		}
		return flatten(root);
	}

	public async Save(entries: readonly SaveEntry[], options: ProviderSaveOptions): Promise<void> {
		await writeAtomic(options.path ?? this.#path, render(entries, options.mode));
	}
}
