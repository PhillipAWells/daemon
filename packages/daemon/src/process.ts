// Starting a worker and killing it with its descendants.
import { execFile, spawn, type ChildProcessWithoutNullStreams } from 'node:child_process';
import { win32 } from 'node:path';

const TASKKILL_TIMEOUT_MS = 10_000;

/** The parts of a child process that {@link killTree} reads. */
export interface KillableChild {
	pid?: number | undefined;
	exitCode: number | null;
	signalCode: NodeJS.Signals | null;
	kill(signal: NodeJS.Signals): boolean;
}

export interface KillDependencies {
	platform: NodeJS.Platform;
	systemRoot: string | undefined;
	killGroup(pid: number): void;
	run(file: string, args: string[], done: (error: Error | null) => void): void;
}

const defaults = (): KillDependencies => ({
	platform: process.platform,
	systemRoot: process.env['SystemRoot'],
	killGroup: (pid) => process.kill(-pid, 'SIGKILL'),
	run: (file, args, done) => {
		execFile(file, args, { windowsHide: true, timeout: TASKKILL_TIMEOUT_MS }, (error) => done(error));
	},
});

/** No shell. On Unix the worker leads its own process group; on Windows its window is hidden. */
export function spawnWorker(
	python: string,
	args: string[],
	options: { cwd: string | undefined; env: Record<string, string> },
): ChildProcessWithoutNullStreams {
	return spawn(python, args, {
		cwd: options.cwd,
		env: options.env,
		detached: process.platform !== 'win32',
		windowsHide: true,
		shell: false,
		stdio: ['pipe', 'pipe', 'pipe'],
	});
}

/** Kills the worker and its descendants. Does nothing once the child has been reaped. */
export function killTree(child: KillableChild, dependencies: KillDependencies = defaults()): void {
	const { pid } = child;
	if (pid === undefined || child.exitCode !== null || child.signalCode !== null) return;
	const fallback = (): void => {
		if (child.exitCode === null && child.signalCode === null) child.kill('SIGKILL');
	};
	if (dependencies.platform === 'win32') {
		const taskkill = win32.join(dependencies.systemRoot ?? 'C:\\Windows', 'System32', 'taskkill.exe');
		dependencies.run(taskkill, ['/pid', String(pid), '/t', '/f'], (error) => {
			if (error) fallback();
		});
		return;
	}
	try {
		dependencies.killGroup(pid);
	} catch {
		fallback();
	}
}
