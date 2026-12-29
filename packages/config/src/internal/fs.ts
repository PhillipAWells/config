/**
 * File rules shared by the file providers, as in the Rust crate: no `..`, no symlink as the final
 * component, regular files only, a size cap and atomic writes. A symlink swapped in between the
 * check and the open is not covered on every platform.
 */
import { constants } from 'node:fs';
import { lstat, open, rename, rm } from 'node:fs/promises';
import { basename, dirname, join } from 'node:path';
import process from 'node:process';
import { ConfigProviderError } from '../errors.js';

export const MAX_READ_BYTES = 10 * 1024 * 1024;

export const FILE_MODE = 0o600;

let tempCounter = 0;

function errnoCode(error: unknown): string {
	return (error as NodeJS.ErrnoException).code ?? 'UNKNOWN';
}

function ioError(path: string, error: unknown): ConfigProviderError {
	if (error instanceof ConfigProviderError) {
		return error;
	}
	return new ConfigProviderError('IO', `Cannot access "${path}" (${errnoCode(error)}).`);
}

/** Rejects an empty path and any `..` segment of the path as written. */
export function checkPath(path: string): void {
	const segments = path.split(process.platform === 'win32' ? /[\\/]/ : '/');
	if (path === '' || segments.includes('..')) {
		throw new ConfigProviderError('PATH_TRAVERSAL', `Path "${path}" is empty or has a ".." segment.`);
	}
}

/** Fails for a symlink. Returns `undefined` when nothing exists at `path`. */
async function inspect(path: string) {
	let stats;
	try {
		stats = await lstat(path);
	} catch (error) {
		if (errnoCode(error) === 'ENOENT') {
			return undefined;
		}
		throw ioError(path, error);
	}
	if (stats.isSymbolicLink()) {
		throw new ConfigProviderError('SYMLINK_REJECTED', `Path "${path}" is a symbolic link.`);
	}
	return stats;
}

/** Reads a regular file of at most `limit` bytes. Returns `undefined` when it does not exist. */
export async function readCapped(path: string, limit = MAX_READ_BYTES): Promise<Buffer | undefined> {
	checkPath(path);
	const notAFile = () => new ConfigProviderError('NOT_A_FILE', `Path "${path}" is not a regular file.`);
	const tooLarge = () => new ConfigProviderError('FILE_TOO_LARGE', `File "${path}" is larger than ${limit} bytes.`);

	const before = await inspect(path);
	if (before === undefined) {
		return undefined;
	}
	// Checked before opening: opening a FIFO can block.
	if (!before.isFile()) {
		throw notAFile();
	}

	let handle;
	try {
		// The flags are absent on Windows.
		handle = await open(path, constants.O_RDONLY | (constants.O_NOFOLLOW ?? 0) | (constants.O_NONBLOCK ?? 0));
	} catch (error) {
		if (errnoCode(error) === 'ENOENT') {
			return undefined;
		}
		throw ioError(path, error);
	}

	try {
		const stats = await handle.stat();
		if (!stats.isFile()) {
			throw notAFile();
		}
		if (stats.size > limit) {
			throw tooLarge();
		}
		// One byte more than the size shows that the file grew.
		const chunks: Buffer[] = [];
		let total = 0;
		for (;;) {
			const chunk = Buffer.alloc(Math.min(64 * 1024, limit + 1 - total));
			const { bytesRead } = await handle.read(chunk, 0, chunk.length, null);
			if (bytesRead === 0) {
				break;
			}
			chunks.push(chunk.subarray(0, bytesRead));
			total += bytesRead;
			if (total > limit) {
				throw tooLarge();
			}
		}
		return Buffer.concat(chunks);
	} catch (error) {
		throw ioError(path, error);
	} finally {
		await handle.close();
	}
}

/**
 * Writes through a temporary file in the same directory, created with `mode`, synced and renamed
 * over `path`. Windows ignores the mode: the file inherits the access list of its directory.
 */
export async function writeAtomic(path: string, text: string, mode = FILE_MODE): Promise<void> {
	checkPath(path);
	await inspect(path);
	const temp = join(dirname(path), `.${basename(path)}.${process.pid}.${tempCounter++}.tmp`);

	let handle;
	try {
		handle = await open(temp, 'wx', mode);
	} catch (error) {
		throw ioError(path, error);
	}

	try {
		try {
			await handle.writeFile(text, 'utf8');
			await handle.sync();
		} finally {
			await handle.close();
		}
		await rename(temp, path);
	} catch (error) {
		// Best effort: the first error is the one worth reporting.
		await rm(temp, { force: true }).catch(() => undefined);
		throw ioError(path, error);
	}
}
