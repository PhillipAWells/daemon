import { describe, expect, it, vi } from 'vitest';

import { killTree, type KillableChild, type KillDependencies } from '../src/process.js';

const child = (overrides: Partial<KillableChild> = {}): KillableChild => ({
	pid: 42,
	exitCode: null,
	signalCode: null,
	kill: vi.fn(() => true),
	...overrides,
});

const dependencies = (platform: NodeJS.Platform, error: Error | null = null): KillDependencies => ({
	platform,
	systemRoot: 'D:\\Windows',
	killGroup: vi.fn(),
	run: vi.fn((_file: string, _args: string[], done: (error: Error | null) => void) => done(error)),
});

describe('killTree', () => {
	it('kills the process group on Unix', () => {
		const deps = dependencies('linux');
		killTree(child(), deps);
		expect(deps.killGroup).toHaveBeenCalledWith(42);
		expect(deps.run).not.toHaveBeenCalled();
	});

	it('runs the system taskkill on Windows', () => {
		const deps = dependencies('win32');
		const target = child();
		killTree(target, deps);
		expect(deps.run).toHaveBeenCalledWith('D:\\Windows\\System32\\taskkill.exe', ['/pid', '42', '/t', '/f'], expect.any(Function));
		expect(target.kill).not.toHaveBeenCalled();
	});

	it('falls back to killing the child', () => {
		const onWindows = child();
		killTree(onWindows, dependencies('win32', new Error('failed')));
		expect(onWindows.kill).toHaveBeenCalledWith('SIGKILL');

		const onUnix = child();
		const deps = dependencies('linux');
		deps.killGroup = () => {
			throw new Error('ESRCH');
		};
		killTree(onUnix, deps);
		expect(onUnix.kill).toHaveBeenCalledWith('SIGKILL');
	});

	it.each([{ exitCode: 0 }, { signalCode: 'SIGKILL' as const }, { pid: undefined }])('leaves a reaped child alone: %o', (state) => {
		const deps = dependencies('linux');
		killTree(child(state), deps);
		expect(deps.killGroup).not.toHaveBeenCalled();
	});
});
