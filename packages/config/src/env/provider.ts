/**
 * Reads the process environment and a `.env` file, and writes `.env` files.
 */
import { join } from 'node:path';
import process from 'node:process';
import { ConfigProviderError } from '../errors.js';
import { checkPath, readCapped, writeAtomic } from '../internal/fs.js';
import type { ConfigProvider, LoadedValue, ProviderSaveOptions, SaveEntry } from '../provider.js';
import { parseDotEnv, parseEnvValue, quoteDotEnvValue, serializeValue } from './parse.js';

export interface EnvProviderOptions {
	name: string;
	/** The `.env` file; `<cwd>/.env` by default. `false` reads the environment only. */
	path?: string | false;
	/** Which side wins when both set a variable. Default `environment`. */
	precedence?: 'environment' | 'file';
	/** Keep only variables that start with one of these, or are in `allowedKeys`. */
	prefix?: string | readonly string[];
	/** Keep only these variables, and those that match `prefix`. */
	allowedKeys?: readonly string[];
	/** Load every value as text. */
	raw?: boolean;
	/** Replaces `process.env`, for tests and for embedding. */
	env?: Readonly<Record<string, string | undefined>>;
}

/** Fails for invalid UTF-8, naming the line only. */
function decode(bytes: Buffer): string {
	const decoder = new TextDecoder('utf-8', { fatal: true });
	try {
		return decoder.decode(bytes);
	} catch {
		let line = 1;
		let start = 0;
		for (;;) {
			const end = bytes.indexOf(0x0a, start);
			try {
				decoder.decode(bytes.subarray(start, end === -1 ? bytes.length : end));
			} catch {
				break;
			}
			if (end === -1) {
				break;
			}
			start = end + 1;
			line++;
		}
		throw new ConfigProviderError('PARSE', `The environment file is not valid UTF-8 at line ${line}.`);
	}
}

function isWritableKey(key: string): boolean {
	return key !== '' && !key.startsWith('#') && !/[=\s\p{Cc}]/u.test(key);
}

function render(entries: readonly SaveEntry[], mode: ProviderSaveOptions['mode']): string {
	const lines: string[] = [];
	for (const entry of entries) {
		if (!isWritableKey(entry.key)) {
			throw new ConfigProviderError('INVALID_KEY', `Key "${entry.key}" cannot be written to an environment file.`);
		}
		if (entry.description !== undefined) {
			lines.push(`# ${entry.description.replace(/[\r\n]/g, ' ').replace(/#/g, '(hash)')}`);
		}
		const raw = mode === 'template' && entry.isSecret ? '' : serializeValue(entry.value);
		if (/[\r\n]/.test(raw)) {
			throw new ConfigProviderError('INVALID_VALUE', `The value of "${entry.key}" has a line break.`);
		}
		lines.push(`${entry.key}=${raw === '' ? '' : quoteDotEnvValue(raw)}`);
	}
	return lines.join('\n');
}

export class EnvProvider implements ConfigProvider {
	public readonly Name: string;
	readonly #path: string | false;
	readonly #fileWins: boolean;
	readonly #prefixes: readonly string[];
	readonly #allowedKeys: ReadonlySet<string>;
	readonly #raw: boolean;
	readonly #env: Readonly<Record<string, string | undefined>> | undefined;

	public constructor(options: EnvProviderOptions) {
		this.Name = options.name;
		this.#path = options.path ?? join(process.cwd(), '.env');
		if (this.#path !== false) {
			checkPath(this.#path);
		}
		this.#fileWins = options.precedence === 'file';
		this.#prefixes = typeof options.prefix === 'string' ? [options.prefix] : [...(options.prefix ?? [])];
		this.#allowedKeys = new Set(options.allowedKeys);
		this.#raw = options.raw === true;
		this.#env = options.env;
	}

	public async Load(): Promise<Map<string, LoadedValue>> {
		const variables = new Map<string, string>();
		for (const [key, value] of Object.entries(this.#env ?? process.env)) {
			if (value !== undefined && this.#admits(key)) {
				variables.set(key, value);
			}
		}

		const bytes = this.#path === false ? undefined : await readCapped(this.#path);
		if (bytes !== undefined) {
			for (const [key, value] of parseDotEnv(decode(bytes))) {
				if (this.#admits(key) && (this.#fileWins || !variables.has(key))) {
					variables.set(key, value);
				}
			}
		}

		return new Map([...variables].map(([key, value]) => [key, this.#raw ? { value } : parseEnvValue(value)]));
	}

	public async Save(entries: readonly SaveEntry[], options: ProviderSaveOptions): Promise<void> {
		const path = options.path ?? this.#path;
		if (path === false) {
			throw new ConfigProviderError('SAVE_UNSUPPORTED', `Provider "${this.Name}" has no file to save to.`);
		}
		await writeAtomic(path, render(entries, options.mode));
	}

	#admits(key: string): boolean {
		if (this.#prefixes.length === 0 && this.#allowedKeys.size === 0) {
			return true;
		}
		return this.#allowedKeys.has(key) || this.#prefixes.some((prefix) => key.startsWith(prefix));
	}
}
