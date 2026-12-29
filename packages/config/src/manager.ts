/**
 * The layered configuration manager: default, then providers in call order, then override.
 */
import type { z } from 'zod';
import {
	ConfigError,
	ConfigNotRegisteredError,
	ConfigNotSetError,
	ConfigProviderError,
	ConfigRegistrationError,
	ConfigValidationError,
} from './errors.js';
import type { ConfigProvider, LoadedValue, SaveEntry } from './provider.js';
import { GetDescription, IsSecretSchema } from './secret.js';

/** A tier that can be read or written on its own. */
export type ConfigSource = 'DEFAULT' | 'OVERRIDE';

export type ValidationWarningHandler = (key: string, providerName: string) => void;

export interface ConfigManagerOptions {
	/** Whether a rejected provider value fails the call instead of being skipped. Default `true`. */
	strict?: boolean;
}

export interface RegisterOptions {
	/** Marks the key secret, in addition to a `Secret()` mark on the schema. */
	secret?: boolean;
}

export interface SaveOptions {
	/** `false` (default) writes a template of defaults; `true` writes the resolved values, secrets included. */
	useCurrentValues?: boolean;
	/** Overrides the path of a file provider. */
	path?: string;
}

/** The rule for a key name, the same as in the Rust crate. */
const INVALID_KEY_NAME = /^$|[=#\p{White_Space}\p{Cc}]/u;

/** Used by the schema factory; not part of the public API. */
export const registerNamespace = Symbol('registerNamespace');

interface Slot {
	schema: z.ZodType;
	secret: boolean;
	description?: string;
	section: string;
	field: string;
}

/** `ok: false` when the schema rejects both the typed value and the original text. */
type Verdict = { ok: true; value: unknown } | { ok: false };

/** Whether every issue says "wrong type", in every branch of a union. Only then is the original text tried. */
function isTypeFailure(issues: readonly z.core.$ZodIssue[]): boolean {
	return issues.every((issue) =>
		issue.code === 'invalid_union' ? issue.errors.every(isTypeFailure) : issue.code === 'invalid_type' || issue.code === 'invalid_value',
	);
}

function check(schema: z.ZodType, loaded: LoadedValue): Verdict {
	const typed = schema.safeParse(loaded.value);
	if (typed.success) {
		return { ok: true, value: typed.data };
	}
	if (loaded.text === undefined || !isTypeFailure(typed.error.issues)) {
		return { ok: false };
	}
	const text = schema.safeParse(loaded.text);
	return text.success ? { ok: true, value: text.data } : { ok: false };
}

/** Copies containers so that a caller cannot change a stored value. Class instances are shared. */
function copy<T>(value: T): T {
	if (Array.isArray(value)) {
		return value.map((item) => copy(item)) as T;
	}
	if (value instanceof Date) {
		return new Date(value.getTime()) as T;
	}
	if (value instanceof Map) {
		return new Map([...value].map(([key, item]) => [key, copy(item)])) as T;
	}
	if (value instanceof Set) {
		return new Set([...value].map((item) => copy(item))) as T;
	}
	if (typeof value === 'object' && value !== null) {
		const prototype = Object.getPrototypeOf(value) as unknown;
		if (prototype === Object.prototype || prototype === null) {
			return Object.fromEntries(Object.entries(value).map(([key, item]) => [key, copy(item)])) as T;
		}
	}
	return value;
}

function rejected(key: string, providerName: string): ConfigValidationError {
	return new ConfigValidationError(key, `the value from provider "${providerName}" was rejected.`);
}

export class ConfigManager {
	readonly #initialStrict: boolean;
	#strict: boolean;
	#slots = new Map<string, Slot>();
	#namespaces = new Map<string, string>();
	#defaults = new Map<string, unknown>();
	#provided = new Map<string, unknown>();
	#overrides = new Map<string, unknown>();
	/** Values of keys that are not registered yet: one layer per provider name, in call order. */
	#raw = new Map<string, Array<{ provider: string; loaded: LoadedValue }>>();
	#handler: ValidationWarningHandler | undefined;
	/** Applies provider loads in call order. */
	#tail: Promise<unknown> = Promise.resolve();

	public constructor(options: ConfigManagerOptions = {}) {
		this.#initialStrict = options.strict ?? true;
		this.#strict = this.#initialStrict;
	}

	/**
	 * Registers a key. The default is `defaultValue`, or the default of the schema; a key with
	 * neither reads as not set. Registering the same key and schema again does nothing. A name that
	 * is empty or holds `=`, `#`, whitespace or a control character throws `ConfigError`.
	 */
	public Register(key: string, schema: z.ZodType, defaultValue?: unknown, options: RegisterOptions = {}): void {
		if (INVALID_KEY_NAME.test(key)) {
			throw new ConfigError(`${JSON.stringify(key)} is not a valid key name.`, 'CONFIG_INVALID_KEY');
		}
		const existing = this.#slots.get(key);
		if (existing !== undefined) {
			if (existing.schema !== schema) {
				throw new ConfigRegistrationError(key);
			}
			return;
		}

		const secret = options.secret === true || IsSecretSchema(schema);
		const parsed = schema.safeParse(defaultValue);
		if (!parsed.success && defaultValue !== undefined) {
			throw new ConfigValidationError(key, 'the default value does not match the schema.', secret ? undefined : { cause: parsed.error });
		}

		let provided: { value: unknown } | undefined;
		const skipped: string[] = [];
		for (const { provider, loaded } of this.#raw.get(key) ?? []) {
			const verdict = check(schema, loaded);
			if (verdict.ok) {
				provided = { value: verdict.value };
			} else if (this.#strict) {
				throw rejected(key, provider);
			} else {
				skipped.push(provider);
			}
		}

		const { section, field } = this.#layout(key);
		this.#slots.set(key, { schema, secret, description: GetDescription(schema), section, field });
		if (parsed.success && parsed.data !== undefined) {
			this.#defaults.set(key, copy(parsed.data));
		}
		if (provided !== undefined) {
			this.#provided.set(key, provided.value);
		}
		this.#raw.delete(key);
		for (const provider of skipped) {
			this.#handler?.(key, provider);
		}
	}

	/** The value of a key: the highest tier that has one, or the tier named by `source`. */
	public Get<T = unknown>(key: string, source?: ConfigSource): T {
		this.#slot(key);
		let tier: Map<string, unknown>;
		if (source === 'DEFAULT') {
			tier = this.#defaults;
		} else if (source === 'OVERRIDE') {
			tier = this.#overrides;
		} else {
			tier = [this.#overrides, this.#provided].find((map) => map.has(key)) ?? this.#defaults;
		}
		if (!tier.has(key)) {
			throw new ConfigNotSetError(key);
		}
		return copy(tier.get(key)) as T;
	}

	/** Writes the override tier, or the default tier. */
	public Set(key: string, value: unknown, target: ConfigSource = 'OVERRIDE'): void {
		const slot = this.#slot(key);
		const parsed = slot.schema.safeParse(value);
		if (!parsed.success) {
			throw new ConfigValidationError(key, 'the value does not match the schema.', slot.secret ? undefined : { cause: parsed.error });
		}
		(target === 'DEFAULT' ? this.#defaults : this.#overrides).set(key, copy(parsed.data));
	}

	public GetSchema(key: string): z.ZodType {
		return this.#slot(key).schema;
	}

	/** `undefined` for a key that is not registered. */
	public IsSecret(key: string): boolean | undefined {
		return this.#slots.get(key)?.secret;
	}

	/** Every key that has a value, with secrets replaced by `***`. */
	public Redact(): Record<string, unknown> {
		const entries: Array<[string, unknown]> = [];
		for (const [key, slot] of this.#slots) {
			const tier = [this.#overrides, this.#provided, this.#defaults].find((map) => map.has(key));
			if (tier !== undefined) {
				entries.push([key, slot.secret ? '***' : copy(tier.get(key))]);
			}
		}
		return Object.fromEntries(entries);
	}

	/**
	 * Loads a provider and layers its values over earlier providers. Loads run concurrently and
	 * apply in call order. A failed call changes nothing.
	 */
	public RegisterProvider(provider: ConfigProvider): Promise<void> {
		const loading = provider.Load();
		// Handled below, once the earlier calls have applied.
		loading.catch(() => undefined);
		const applied = this.#tail.then(async () => this.#apply(provider.Name, await loading));
		this.#tail = applied.catch(() => undefined);
		return applied;
	}

	/** Hands every registered key to the provider. */
	public async Save(provider: ConfigProvider, options: SaveOptions = {}): Promise<void> {
		if (provider.Save === undefined) {
			throw new ConfigProviderError('SAVE_UNSUPPORTED', `Provider "${provider.Name}" cannot save.`);
		}
		const mode = options.useCurrentValues === true ? 'snapshot' : 'template';
		const entries: SaveEntry[] = [];
		for (const [key, slot] of this.#slots) {
			const tiers = mode === 'snapshot' ? [this.#overrides, this.#provided, this.#defaults] : [this.#defaults];
			const withheld = mode === 'template' && slot.secret;
			const value = withheld ? undefined : copy(tiers.find((map) => map.has(key))?.get(key));
			const entry: SaveEntry = { key, section: slot.section, field: slot.field, value, isSecret: slot.secret };
			if (slot.description !== undefined) {
				entry.description = slot.description;
			}
			entries.push(entry);
		}
		await provider.Save(entries, options.path === undefined ? { mode } : { mode, path: options.path });
	}

	/** Forgets provider values of keys that are not registered. Returns how many keys were dropped. */
	public DiscardUnregistered(): number {
		const count = this.#raw.size;
		this.#raw.clear();
		return count;
	}

	/** Applies to calls made afterwards. */
	public SetStrict(strict: boolean): void {
		this.#strict = strict;
	}

	/** Called with the key and provider name when lenient validation skips a value. */
	public SetValidationWarningHandler(handler: ValidationWarningHandler | undefined): void {
		this.#handler = handler;
	}

	/** Clears every key, value, namespace and handler, and restores the constructor's strictness. */
	public Reset(): void {
		this.#slots.clear();
		this.#namespaces.clear();
		this.#defaults.clear();
		this.#provided.clear();
		this.#overrides.clear();
		this.#raw.clear();
		this.#handler = undefined;
		this.#strict = this.#initialStrict;
	}

	/** Keys that start with `prefix` and are registered later belong to `section`. */
	public [registerNamespace](prefix: string, section: string): void {
		this.#namespaces.set(prefix, section);
	}

	#slot(key: string): Slot {
		const slot = this.#slots.get(key);
		if (slot === undefined) {
			throw new ConfigNotRegisteredError(key);
		}
		return slot;
	}

	/** Splits by the longest registered prefix that leaves a field. */
	#layout(key: string): { section: string; field: string } {
		for (let end = key.length - 1; end > 0; end--) {
			const section = this.#namespaces.get(key.slice(0, end));
			if (section !== undefined) {
				return { section, field: key.slice(end) };
			}
		}
		return { section: '', field: key };
	}

	#apply(providerName: string, loaded: Map<string, LoadedValue>): void {
		const accepted: Array<[string, unknown]> = [];
		const pending: Array<[string, LoadedValue]> = [];
		const skipped: string[] = [];
		for (const [key, value] of loaded) {
			const slot = this.#slots.get(key);
			if (slot === undefined) {
				pending.push([key, value]);
				continue;
			}
			const verdict = check(slot.schema, value);
			if (verdict.ok) {
				accepted.push([key, verdict.value]);
			} else if (this.#strict) {
				throw rejected(key, providerName);
			} else {
				skipped.push(key);
			}
		}

		for (const [key, value] of accepted) {
			this.#provided.set(key, value);
		}
		for (const [key, value] of pending) {
			const layers = (this.#raw.get(key) ?? []).filter((layer) => layer.provider !== providerName);
			layers.push({ provider: providerName, loaded: value });
			this.#raw.set(key, layers);
		}
		for (const key of skipped) {
			this.#handler?.(key, providerName);
		}
	}
}

/** The process-wide manager. */
export const globalConfig = new ConfigManager();
