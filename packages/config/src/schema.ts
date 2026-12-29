/**
 * Registers a Zod object schema as a namespace of keys and returns typed accessors.
 */
import type { z } from 'zod';
import { ConfigNotSetError } from './errors.js';
import { type ConfigManager, type ConfigSource, globalConfig, registerNamespace } from './manager.js';
import { IsMarkedSecret } from './secret.js';

export interface ConfigSchemaObject<T> {
	readonly name: string;
	Get<K extends keyof T & string>(key: K): T[K];
	Set<K extends keyof T & string>(key: K, value: T[K], target?: ConfigSource): void;
	/** Every field that has a value, with secrets replaced by `***`. */
	Redact(): Partial<Record<keyof T & string, unknown>>;
	IsSecret(key: keyof T & string): boolean;
}

/**
 * Registers each field of `schema` as `NAME_FIELD`, where `NAME` is `name` in upper case.
 */
export function RegisterConfigSchema<TShape extends z.ZodRawShape>(
	name: string,
	schema: z.ZodObject<TShape>,
	manager: ConfigManager = globalConfig,
): ConfigSchemaObject<z.output<z.ZodObject<TShape>>> {
	type Values = z.output<z.ZodObject<TShape>>;
	const section = name.toUpperCase();
	const prefix = `${section}_`;
	manager[registerNamespace](prefix, section);

	const fields = Object.keys(schema.shape);
	const secret = IsMarkedSecret(schema);
	for (const field of fields) {
		manager.Register(prefix + field, schema.shape[field] as unknown as z.ZodType, undefined, { secret });
	}

	const IsSecret = (key: keyof Values & string): boolean => manager.IsSecret(prefix + key) === true;

	return {
		name,
		Get: <K extends keyof Values & string>(key: K) => manager.Get<Values[K]>(prefix + key),
		Set: (key, value, target) => manager.Set(prefix + key, value, target),
		IsSecret,
		Redact: () => {
			const entries: Array<[string, unknown]> = [];
			for (const field of fields) {
				try {
					const value = manager.Get(prefix + field);
					entries.push([field, manager.IsSecret(prefix + field) === true ? '***' : value]);
				} catch (error) {
					if (!(error instanceof ConfigNotSetError)) {
						throw error;
					}
				}
			}
			return Object.fromEntries(entries) as Partial<Record<keyof Values & string, unknown>>;
		},
	};
}
