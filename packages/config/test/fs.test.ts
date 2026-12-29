import { execFileSync } from 'node:child_process';
import { mkdir, readdir, readFile, stat, symlink, writeFile } from 'node:fs/promises';
import process from 'node:process';
import { describe, expect, it } from 'vitest';
import { checkPath, readCapped, writeAtomic } from '../src/internal/fs.js';
import { useTempDir } from './helpers.js';

const temp = useTempDir();
const code = (value: string) => expect.objectContaining({ Code: value }) as unknown;

/** Returns false where the platform refuses to create links. */
async function link(target: string, path: string): Promise<boolean> {
	try {
		await symlink(target, path, 'file');
		return true;
	} catch (error) {
		if ((error as NodeJS.ErrnoException).code === 'EPERM') {
			return false;
		}
		throw error;
	}
}

describe('S2: paths', () => {
	it.each(['', '..', '../a', 'a/../b', 'a/b/..', '/a/../b'])('rejects %j', (path) => {
		expect(() => checkPath(path)).toThrow(code('PATH_TRAVERSAL') as Error);
	});

	it('accepts names that only contain dots', () => {
		expect(() => checkPath('a/..b/c..')).not.toThrow();
	});
});

describe('S3: writes', () => {
	it('replaces the file and leaves no temporary file', async () => {
		const path = temp('out');
		await writeAtomic(path, 'one');
		await writeAtomic(path, 'two');
		expect(await readFile(path, 'utf8')).toBe('two');
		expect(await readdir(temp())).toEqual(['out']);
	});

	it.skipIf(process.platform === 'win32')('creates the file with mode 0600', async () => {
		await writeAtomic(temp('out'), 'x');
		expect((await stat(temp('out'))).mode & 0o777).toBe(0o600);
	});

	it('removes the temporary file when the rename fails', async () => {
		await mkdir(temp('dir'));
		await expect(writeAtomic(temp('dir'), 'x')).rejects.toEqual(code('IO'));
		expect(await readdir(temp())).toEqual(['dir']);
	});

	it('reports a missing parent directory', async () => {
		await expect(writeAtomic(temp('none/out'), 'x')).rejects.toEqual(code('IO'));
	});
});

describe('S6: reads', () => {
	it('returns undefined for a missing file', async () => {
		expect(await readCapped(temp('none'))).toBeUndefined();
	});

	it('reads up to the limit and rejects a larger file', async () => {
		await writeFile(temp('f'), '12345');
		expect((await readCapped(temp('f'), 5))?.toString()).toBe('12345');
		await expect(readCapped(temp('f'), 4)).rejects.toEqual(code('FILE_TOO_LARGE'));
	});

	it('rejects a directory', async () => {
		await expect(readCapped(temp())).rejects.toEqual(code('NOT_A_FILE'));
	});

	it.skipIf(process.platform === 'win32')('rejects a FIFO without blocking', async () => {
		execFileSync('mkfifo', [temp('fifo')]);
		await expect(readCapped(temp('fifo'))).rejects.toEqual(code('NOT_A_FILE'));
	});
});

describe('S12: symbolic links', () => {
	it('rejects a link as the final component', async (context) => {
		await writeFile(temp('target'), 'keep');
		if (!(await link(temp('target'), temp('link')))) {
			context.skip();
		}
		await expect(readCapped(temp('link'))).rejects.toEqual(code('SYMLINK_REJECTED'));
		await expect(writeAtomic(temp('link'), 'x')).rejects.toEqual(code('SYMLINK_REJECTED'));
		expect(await readFile(temp('target'), 'utf8')).toBe('keep');
	});

	it('accepts a linked parent directory', async () => {
		await mkdir(temp('real'));
		// A junction needs no privilege on Windows.
		await symlink(temp('real'), temp('linked'), 'junction');
		await writeAtomic(temp('linked/f'), 'x');
		expect((await readCapped(temp('linked/f')))?.toString()).toBe('x');
	});
});
