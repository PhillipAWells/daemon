import { describe, expect, it } from 'vitest';

import { buildEnvironment, findPython, meetsVersion } from '../src/python.js';

const only =
	(...files: string[]) =>
	(path: string): boolean =>
		files.includes(path);

describe('findPython', () => {
	it('prefers python3 on any PATH entry over python', () => {
		const env = { PATH: '/a:/b' };
		expect(findPython(env, 'linux', only('/a/python', '/b/python3'))).toBe('/b/python3');
		expect(findPython(env, 'linux', only('/b/python'))).toBe('/b/python');
	});

	it('skips empty and relative entries, so the current directory is never searched', () => {
		const tried: string[] = [];
		const probe = (path: string): boolean => {
			tried.push(path);
			return false;
		};
		expect(() => findPython({ PATH: ':.:bin:/a' }, 'linux', probe)).toThrow(expect.objectContaining({ code: 'python_not_found' }));
		expect(tried).toStrictEqual(['/a/python3', '/a/python']);
	});

	it('searches for executables only on Windows', () => {
		const tried: string[] = [];
		const probe = (path: string): boolean => {
			tried.push(path);
			return false;
		};
		const env = { Path: ';.;bin;\\rooted;C:relative;"C:\\Py";\\\\host\\share' };
		expect(() => findPython(env, 'win32', probe)).toThrow();
		expect(tried).toStrictEqual([
			'C:\\Py\\python.exe',
			'\\\\host\\share\\python.exe',
			'C:\\Py\\python3.exe',
			'\\\\host\\share\\python3.exe',
		]);
	});

	it('fails without PATH', () => {
		expect(() => findPython({}, 'linux', () => true)).toThrow();
	});
});

describe('meetsVersion', () => {
	it.each([
		['3.11.0', '3.11', true],
		['3.13.1', '3.11', true],
		['3.15.0b1', '3.15', true],
		['4.0.0', '3.11', true],
		['3.10.9', '3.11', false],
		['3.11.1', '3.11.2', false],
		['unknown', '3.11', false],
	])('%s against %s', (found, minimum, expected) => {
		expect(meetsVersion(found, minimum)).toBe(expected);
	});
});

describe('buildEnvironment', () => {
	const base = { env: {}, inheritEnv: false, maxFrameBytes: 10 };
	const added = { PYTHONUTF8: '1', PAWELLS_DAEMON_MAX_FRAME_BYTES: '10' };

	it('keeps the POSIX allow-list only', () => {
		const parent = { PATH: '/bin', HOME: '/h', LC_ALL: 'C', SECRET: 's', Path: 'no', PYTHONPATH: '/no' };
		expect(buildEnvironment({ ...base, parent, env: { EXTRA: '1' }, platform: 'linux' })).toStrictEqual({
			PATH: '/bin',
			HOME: '/h',
			LC_ALL: 'C',
			EXTRA: '1',
			...added,
		});
	});

	it('keeps the Windows allow-list only, ignoring case', () => {
		const parent = { Path: 'C:\\bin', SYSTEMROOT: 'C:\\Windows', HOME: 'no', SECRET: 's' };
		expect(buildEnvironment({ ...base, parent, env: { PATH: 'C:\\other' }, platform: 'win32' })).toStrictEqual({
			PATH: 'C:\\other',
			SYSTEMROOT: 'C:\\Windows',
			...added,
		});
	});

	it('copies everything with inheritEnv and puts the helper first on PYTHONPATH', () => {
		const environment = buildEnvironment({
			...base,
			parent: { SECRET: 's', PYTHONPATH: '/mine' },
			inheritEnv: true,
			helperPath: '/helper',
			platform: 'linux',
		});
		expect(environment).toStrictEqual({ SECRET: 's', PYTHONPATH: '/helper:/mine', ...added });
	});
});
