/**
 * Secret marking and schema metadata.
 */
import { z } from 'zod';

declare module 'zod' {
	interface GlobalMeta {
		secret?: boolean;
	}
}

/** Marks a schema as secret: its values are redacted and never written to a template. */
export function Secret<T extends z.ZodType>(schema: T): T {
	return schema.meta({ secret: true }) as T;
}

interface SchemaNode {
	_zod: { parent?: unknown; def: Record<string, unknown> };
}

function isSchema(value: unknown): value is SchemaNode {
	return typeof value === 'object' && value !== null && '_zod' in value;
}

/** Definition members of a wrapper that hold a schema of the same value. */
const WRAPPERS = ['innerType', 'in', 'out'];

/** Definition members of a container that hold the schema of a part of the value. */
const CONTAINERS = ['element', 'keyType', 'valueType', 'catchall', 'rest', 'left', 'right'];

/** A recursive schema factory builds new schemas without end. */
const MAX_SCHEMAS = 10_000;

/**
 * The schema and every schema it wraps: parents, inner types, both sides of a pipe, union options
 * and lazy targets. With `parts`, also the schemas of elements, fields, keys, values and both
 * sides of an intersection. Outer schemas come first.
 */
function* wrapped(schema: z.ZodType, parts = false): Generator<z.ZodType> {
	const seen = new Set<unknown>();
	const queue: unknown[] = [schema];
	for (let index = 0; index < queue.length; index++) {
		const node = queue[index];
		if (!isSchema(node) || seen.has(node)) {
			continue;
		}
		seen.add(node);
		yield node as unknown as z.ZodType;

		const { parent, def } = node._zod;
		queue.push(parent, ...WRAPPERS.map((member) => def[member]));
		if (Array.isArray(def.options)) {
			queue.push(...(def.options as unknown[]));
		}
		if (typeof def.getter === 'function') {
			queue.push((def.getter as () => unknown)());
		}
		if (parts) {
			queue.push(...CONTAINERS.map((member) => def[member]));
			if (Array.isArray(def.items)) {
				queue.push(...(def.items as unknown[]));
			}
			if (typeof def.shape === 'object' && def.shape !== null) {
				queue.push(...Object.values(def.shape));
			}
		}
	}
}

function isMarked(schema: z.ZodType): boolean {
	return z.globalRegistry.get(schema)?.secret === true;
}

/** Whether the schema of the value itself carries the secret mark, ignoring the parts of a container. */
export function IsMarkedSecret(schema: z.ZodType): boolean {
	return [...wrapped(schema)].some(isMarked);
}

/**
 * Whether the schema, or the schema of any part of its value, carries the secret mark. A schema too
 * large to search counts as secret.
 */
export function IsSecretSchema(schema: z.ZodType): boolean {
	let count = 0;
	for (const node of wrapped(schema, true)) {
		if (isMarked(node) || ++count > MAX_SCHEMAS) {
			return true;
		}
	}
	return false;
}

/** The first description found in the chain. */
export function GetDescription(schema: z.ZodType): string | undefined {
	for (const node of wrapped(schema)) {
		const description = z.globalRegistry.get(node)?.description;
		if (description !== undefined) {
			return description;
		}
	}
	return undefined;
}
