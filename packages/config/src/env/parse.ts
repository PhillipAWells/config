/**
 * The `.env` grammar and value typing, as in the Rust crate.
 */
import type { LoadedValue } from '../provider.js';

const COMMENT_AFTER_QUOTE = /^\s+#/;

/** Reverses the quoting of double-quoted text: only `\\` and `\"` are escapes. */
function unescape(inner: string): string {
	return inner.replace(/\\(["\\])/g, '$1');
}

/** The text of a quoted value followed by nothing or by a comment. */
function quotedWithComment(value: string): string | undefined {
	const quote = value[0];
	if (quote !== '"' && quote !== "'") {
		return undefined;
	}
	for (let index = 1; index < value.length; index++) {
		if (quote === '"' && value[index] === '\\') {
			index++;
		} else if (value[index] === quote) {
			const rest = value.slice(index + 1);
			if (rest !== '' && !COMMENT_AFTER_QUOTE.test(rest)) {
				return undefined;
			}
			const inner = value.slice(1, index);
			return quote === '"' ? unescape(inner) : inner;
		}
	}
	return undefined;
}

function parseText(value: string): string {
	const quoted = quotedWithComment(value);
	if (quoted !== undefined) {
		return quoted;
	}
	if (value.length >= 2 && value.startsWith('"') && value.endsWith('"')) {
		return unescape(value.slice(1, -1));
	}
	if (value.length >= 2 && value.startsWith("'") && value.endsWith("'")) {
		return value.slice(1, -1);
	}
	const comment = value.search(/\s#/);
	return comment === -1 ? value : value.slice(0, comment).trim();
}

/** Parses `.env` text into raw strings. Later duplicates win. */
export function parseDotEnv(text: string): Map<string, string> {
	const result = new Map<string, string>();
	for (const rawLine of text.split('\n')) {
		const line = rawLine.trim();
		const equals = line.indexOf('=');
		if (line.startsWith('#') || equals === -1) {
			continue;
		}
		const key = line
			.slice(0, equals)
			.trim()
			.replace(/^export\s+/, '');
		if (key !== '') {
			result.set(key, parseText(line.slice(equals + 1).trim()));
		}
	}
	return result;
}

/** Wraps a value in double quotes, escaping `\` and `"`. */
export function quoteDotEnvValue(value: string): string {
	return `"${value.replace(/["\\]/g, '\\$&')}"`;
}

/** The text of a value before quoting. */
export function serializeValue(value: unknown): string {
	if (value === null || value === undefined) {
		return '';
	}
	if (value instanceof Date) {
		return value.toISOString();
	}
	return typeof value === 'object' ? JSON.stringify(value) : String(value);
}

const INTEGER_LITERAL = /^-?\d+$/;

/** Whether a JSON number literal survives as a JavaScript number. */
function isExact(literal: string, value: number): boolean {
	if (!Number.isFinite(value)) {
		return false;
	}
	if (value === 0) {
		// A non-zero mantissa that became zero has underflowed.
		return !/[1-9]/.test(literal.split(/[eE]/)[0] ?? '');
	}
	return !INTEGER_LITERAL.test(literal) || Number.isSafeInteger(value);
}

/** The literals of a JSON array text, for the exactness test of each number. */
function arrayLiterals(text: string): string[] {
	return text
		.trim()
		.slice(1, -1)
		.split(',')
		.map((item) => item.trim());
}

function typeOf(text: string): { value: unknown } | undefined {
	const trimmed = text.trim();
	if (!/^(?:[{["]|-?\d|(?:true|false|null)$)/.test(trimmed)) {
		return undefined;
	}
	let value: unknown;
	try {
		value = JSON.parse(text);
	} catch {
		return undefined;
	}
	if (typeof value === 'number') {
		return isExact(trimmed, value) ? { value } : undefined;
	}
	if (Array.isArray(value)) {
		const kind = typeof value[0];
		const scalar = kind === 'string' || kind === 'number' || kind === 'boolean';
		if (value.length > 0 && !(scalar && value.every((item) => typeof item === kind))) {
			return undefined;
		}
		if (kind === 'number') {
			const literals = arrayLiterals(text);
			if (!value.every((item, index) => isExact(literals[index] ?? '', item as number))) {
				return undefined;
			}
		}
		return { value };
	}
	// Objects stay text.
	return typeof value === 'object' && value !== null ? undefined : { value };
}

/**
 * Types environment text on a best-effort basis: booleans, `null`, quoted strings, numbers that
 * are exact and arrays of one scalar type. Everything else stays text.
 */
export function parseEnvValue(text: string): LoadedValue {
	const typed = typeOf(text);
	if (typed === undefined) {
		return { value: text };
	}
	return typed.value === text ? { value: text } : { value: typed.value, text };
}
