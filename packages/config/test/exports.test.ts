import { readFileSync } from 'node:fs';
import { describe, expect, it } from 'vitest';
import * as core from '../src/index.js';
import * as env from '../src/env/index.js';
import * as json from '../src/json/index.js';

describe('public exports', () => {
	it('matches the recorded names', () => {
		expect({
			'.': Object.keys(core).sort(),
			'./env': Object.keys(env).sort(),
			'./json': Object.keys(json).sort(),
		}).toMatchSnapshot();
	});

	it('keeps Node modules out of the main entry point', () => {
		const seen = new Set<string>();
		const visit = (file: string) => {
			if (seen.has(file)) {
				return;
			}
			seen.add(file);
			const text = readFileSync(new URL(`../src/${file}`, import.meta.url), 'utf8');
			for (const [, specifier = ''] of text.matchAll(/from '([^']+)'/g)) {
				expect(specifier.startsWith('node:'), `${file} imports ${specifier}`).toBe(false);
				if (specifier.startsWith('./')) {
					visit(specifier.slice(2).replace(/\.js$/, '.ts'));
				}
			}
		};
		visit('index.ts');
		expect(seen.size).toBeGreaterThan(3);
	});
});
