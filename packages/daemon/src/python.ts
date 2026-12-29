// Interpreter lookup, version comparison and the worker's environment.
import { accessSync, constants, statSync } from 'node:fs';
import { posix, win32 } from 'node:path';

import { DaemonError } from './errors.js';

export type Environment = Record<string, string | undefined>;

const POSIX_ALLOWED = ['PATH', 'HOME', 'USER', 'LOGNAME', 'LANG', 'TZ', 'TMPDIR', 'SHELL'];
const WINDOWS_ALLOWED = [
	'SystemRoot',
	'ComSpec',
	'PATH',
	'PATHEXT',
	'TEMP',
	'TMP',
	'USERPROFILE',
	'APPDATA',
	'LOCALAPPDATA',
	'windir',
	'ProgramData',
].map((name) => name.toUpperCase());

// A drive or UNC path. `\dir` is relative to the current drive, so it does not count.
const WINDOWS_ABSOLUTE = /^(?:[A-Za-z]:[\\/]|\\\\)/;

export function isAbsolutePath(path: string, platform: NodeJS.Platform): boolean {
	return platform === 'win32' ? WINDOWS_ABSOLUTE.test(path) : posix.isAbsolute(path);
}

function isExecutableFile(path: string): boolean {
	try {
		if (!statSync(path).isFile()) return false;
		if (process.platform !== 'win32') accessSync(path, constants.X_OK);
		return true;
	} catch {
		return false;
	}
}

/** The value of `name`; Windows variable names ignore case. */
function lookup(env: Environment, name: string, platform: NodeJS.Platform): string | undefined {
	if (platform !== 'win32') return env[name];
	const key = Object.keys(env).find((candidate) => candidate.toUpperCase() === name.toUpperCase());
	return key === undefined ? undefined : env[key];
}

/** Searches the absolute entries of `PATH` only: never the current directory, never a batch file. */
export function findPython(
	env: Environment,
	platform: NodeJS.Platform = process.platform,
	isExecutable: (path: string) => boolean = isExecutableFile,
): string {
	const windows = platform === 'win32';
	const { delimiter, join } = windows ? win32 : posix;
	const directories = (lookup(env, 'PATH', platform) ?? '')
		.split(delimiter)
		.map((entry) => (windows ? entry.replace(/^"(.*)"$/, '$1') : entry))
		.filter((entry) => isAbsolutePath(entry, platform));
	for (const name of windows ? ['python.exe', 'python3.exe'] : ['python3', 'python']) {
		for (const directory of directories) {
			const candidate = join(directory, name);
			if (isExecutable(candidate)) return candidate;
		}
	}
	throw new DaemonError('python_not_found', 'No Python interpreter was found on PATH.');
}

/** The numbers of `3`, `3.11` or `3.13.0rc1`, or undefined if it does not start with one. */
export function parseVersion(version: string): number[] | undefined {
	const match = /^(\d+)(?:\.(\d+))?(?:\.(\d+))?/.exec(version);
	return match?.slice(1).map((part) => Number(part ?? 0));
}

export function meetsVersion(version: string, minimum: string): boolean {
	const found = parseVersion(version);
	const wanted = parseVersion(minimum);
	if (found === undefined || wanted === undefined) return false;
	const differs = found.findIndex((part, index) => part !== wanted[index]);
	return differs < 0 || (found[differs] as number) > (wanted[differs] as number);
}

export interface EnvironmentOptions {
	parent: Environment;
	env: Record<string, string>;
	inheritEnv: boolean;
	maxFrameBytes: number;
	/** Directory put first on `PYTHONPATH`. */
	helperPath?: string | undefined;
	platform?: NodeJS.Platform;
}

/** The allow-listed part of `parent` (or all of it), then `env`, then the protocol variables. */
export function buildEnvironment(options: EnvironmentOptions): Record<string, string> {
	const platform = options.platform ?? process.platform;
	const windows = platform === 'win32';
	const normalize = (name: string): string => (windows ? name.toUpperCase() : name);
	const allowed = (name: string): boolean =>
		windows ? WINDOWS_ALLOWED.includes(normalize(name)) : POSIX_ALLOWED.includes(name) || name.startsWith('LC_');
	// Keyed by the normalized name, so that one variable is not set twice under two spellings.
	const result = new Map<string, [string, string]>();
	const set = (name: string, value: string): void => {
		result.set(normalize(name), [name, value]);
	};
	for (const [name, value] of Object.entries(options.parent)) {
		if (value !== undefined && (options.inheritEnv || allowed(name))) set(name, value);
	}
	for (const [name, value] of Object.entries(options.env)) set(name, value);

	set('PYTHONUTF8', '1');
	set('PAWELLS_DAEMON_MAX_FRAME_BYTES', String(options.maxFrameBytes));
	if (options.helperPath !== undefined) {
		const rest = result.get(normalize('PYTHONPATH'))?.[1];
		set('PYTHONPATH', rest ? `${options.helperPath}${(windows ? win32 : posix).delimiter}${rest}` : options.helperPath);
	}
	return Object.fromEntries(result.values());
}
