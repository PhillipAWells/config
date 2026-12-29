/**
 * The provider contract.
 */

/** A value a provider loaded. */
export interface LoadedValue {
	/** The typed value. */
	value: unknown;
	/** The original text, when typing changed it; tried when the schema rejects the type of `value`. */
	text?: string;
}

/** `template` writes defaults and no secret; `snapshot` writes the resolved values, secrets included. */
export type SaveMode = 'template' | 'snapshot';

/** One registered key, as handed to `ConfigProvider.Save`. */
export interface SaveEntry {
	/** Full key name, for example `DATABASE_HOST`. */
	key: string;
	/** Section of the key, or the empty string. */
	section: string;
	/** Field within the section; equals `key` when there is no section. */
	field: string;
	/** Absent for an unset key and for a secret in a template. */
	value: unknown;
	isSecret: boolean;
	description?: string;
}

export interface ProviderSaveOptions {
	mode: SaveMode;
	/** Overrides the path of a file provider for this call. */
	path?: string;
}

/** A source of configuration values, and optionally a destination. */
export interface ConfigProvider {
	readonly Name: string;
	Load(): Promise<Map<string, LoadedValue>>;
	Save?(entries: readonly SaveEntry[], options: ProviderSaveOptions): Promise<void>;
}
