import { setTimeout as delay } from 'node:timers/promises';
import { afterEach, describe, expect, it, vi } from 'vitest';

import { DaemonError, PythonWorker, type ExitInfo } from '../src/index.js';
import { createWorker, stopWorkers, WORKER } from './helpers.js';

afterEach(stopWorkers);

const code = (expected: string): object => expect.objectContaining({ name: 'DaemonError', code: expected }) as object;

function isAlive(pid: number): boolean {
	try {
		process.kill(pid, 0);
		return true;
	} catch {
		return false;
	}
}

describe('requests', () => {
	it('starts lazily and only once', async () => {
		const worker = createWorker();
		expect(worker.state).toBe('idle');
		const first = worker.request('echo', 1);
		const started = worker.start();
		expect(worker.state).toBe('starting');
		await started;
		expect(worker.state).toBe('ready');
		await expect(first).resolves.toBe(1);
	});

	it.each([1, 4])('correlates concurrent requests with maxConcurrent %i', async (maxConcurrent) => {
		const worker = createWorker({ maxConcurrent, env: { CONFORMANCE_MAX_WORKERS: '4' } });
		const sent = Array.from({ length: 12 }, (_, index) => index);
		await expect(Promise.all(sent.map((index) => worker.request('echo', index)))).resolves.toStrictEqual(sent);
	});

	it('runs no more than maxConcurrent requests at once', async () => {
		const worker = createWorker({ maxConcurrent: 2, maxQueued: 2, env: { CONFORMANCE_MAX_WORKERS: '4' } });
		const running = Array.from({ length: 4 }, () => worker.request('sleep', { ms: 200 }));
		await expect(worker.request('echo')).rejects.toStrictEqual(code('queue_full'));
		await worker.start();
		const started = Date.now();
		await Promise.all(running);
		expect(Date.now() - started).toBeGreaterThan(300);
	});

	it('round-trips U+2028, U+2029 and characters outside the basic plane', async () => {
		const text = 'a\u2028b\u2029c \u{1F600}'.repeat(20_000);
		await expect(createWorker().request('echo', text)).resolves.toBe(text);
	});

	it('is not corrupted by output of the worker', async () => {
		const lines: string[] = [];
		const worker = createWorker({ onStderr: (line) => lines.push(line) });
		await expect(worker.request('print_noise', [1])).resolves.toStrictEqual([1]);
		await expect(worker.request('echo', 2)).resolves.toBe(2);
		await worker.stop();
		const expected = ['print', 'sys.stdout', 'sys.__stdout__', 'fd 1', 'a child process'].map((source) => `noise from ${source}`);
		expect(lines).toStrictEqual(expect.arrayContaining(expected));
		expect(worker.stderrTail).toStrictEqual(lines.slice(-50));
	});

	it('reports errors of the worker without quoting them in the message', async () => {
		const worker = createWorker();
		const raised = await worker.request('raise', { message: 'secret-value' }).catch((error: unknown) => error as DaemonError);
		expect(raised).toBeInstanceOf(DaemonError);
		expect((raised as DaemonError).message).toBe('The worker returned an error (internal).');
		expect((raised as DaemonError).remote?.message).toBe('ValueError: secret-value');
		await expect(worker.request('raise_request_error', { a: 1 })).rejects.toMatchObject({
			code: 'remote',
			remote: { code: 'not_allowed', message: 'Not allowed.', data: { a: 1 } },
		});
		await expect(worker.request('missing')).rejects.toMatchObject({ remote: { code: 'unknown_method' } });
		await expect(worker.request('bad_result')).rejects.toMatchObject({ remote: { code: 'encode_error' } });
		expect(worker.state).toBe('ready');
	});

	it('fails only the request that is too large, in either direction', async () => {
		const worker = createWorker({ maxFrameBytes: 4096 });
		await expect(worker.request('echo', 'x'.repeat(5000))).rejects.toStrictEqual(code('frame_too_large'));
		await expect(worker.request('big', { size: 5000 })).rejects.toMatchObject({ remote: { code: 'frame_too_large' } });
		await expect(worker.request('echo', NaN)).rejects.toStrictEqual(code('encode'));
		await expect(worker.request('not a method')).rejects.toStrictEqual(code('encode'));
		await expect(worker.request('big', { size: 10 })).resolves.toBe('x'.repeat(10));
	});

	it('aborts a waiting and a sent request', async () => {
		const worker = createWorker();
		await worker.start();
		const sent = new AbortController();
		const queued = new AbortController();
		const first = worker.request('sleep', { ms: 300 }, { signal: sent.signal });
		const second = worker.request('echo', 1, { signal: queued.signal });
		const third = worker.request('echo', 3);
		queued.abort();
		await expect(second).rejects.toStrictEqual(code('aborted'));
		setTimeout(() => sent.abort(), 50);
		await expect(first).rejects.toStrictEqual(code('aborted'));
		await expect(third).resolves.toBe(3);
		await expect(worker.request('echo', 1, { signal: sent.signal })).rejects.toStrictEqual(code('aborted'));
	});

	it('ignores the late reply after a timeout', async () => {
		const exits: ExitInfo[] = [];
		const worker = createWorker({ onExit: (exit) => exits.push(exit) });
		await worker.start();
		await expect(worker.request('sleep', { ms: 400 }, { timeoutMs: 50 })).rejects.toStrictEqual(code('request_timeout'));
		await expect(worker.request('echo', 1)).resolves.toBe(1);
		expect(exits).toStrictEqual([]);
	});

	it('kills the worker on timeout if asked to, and restarts it', async () => {
		const exits: ExitInfo[] = [];
		const worker = createWorker({ killOnTimeout: true, maxConcurrent: 2, onExit: (exit) => exits.push(exit) });
		await worker.start();
		const slow = worker.request('sleep', { ms: 30_000 }, { timeoutMs: 100 });
		const other = worker.request('echo', 1);
		await Promise.all([
			expect(slow).rejects.toStrictEqual(code('request_timeout')),
			expect(other).rejects.toStrictEqual(code('worker_exited')),
		]);
		await expect(worker.request('echo', 2)).resolves.toBe(2);
		await vi.waitFor(() => expect(exits).toHaveLength(1));
		expect(exits[0]?.expected).toBe(false);
	});

	it('restarts after a crash', async () => {
		const exits: ExitInfo[] = [];
		const worker = createWorker({ onExit: (exit) => exits.push(exit) });
		const crash = worker.request('exit', { code: 3 });
		const queued = worker.request('echo', 'queued');
		await expect(crash).rejects.toStrictEqual(code('worker_exited'));
		await expect(queued).resolves.toBe('queued');
		expect(exits).toStrictEqual([{ code: 3, signal: null, expected: false }]);
	});
});

describe('start', () => {
	it('times out', async () => {
		const worker = createWorker({ startTimeoutMs: 200, env: { CONFORMANCE_START_DELAY_MS: '30000' } });
		await expect(worker.start()).rejects.toStrictEqual(code('start_timeout'));
		expect(worker.state).toBe('idle');
	});

	it('reports a missing dependency', async () => {
		const worker = createWorker({ env: { CONFORMANCE_REQUIRES: 'no-such-distribution-xyz' } });
		await expect(worker.start()).rejects.toMatchObject({ code: 'dependency_missing', remote: { code: 'dependency_missing' } });
	});

	it('rejects an old Python', async () => {
		await expect(createWorker({ minPythonVersion: '99.0' }).start()).rejects.toStrictEqual(code('python_version'));
	});

	it('fails on stray output on stdout', async () => {
		const worker = createWorker({ env: { CONFORMANCE_GARBAGE: '1' } });
		const error = await worker.request('echo', 1).catch((caught: unknown) => caught as DaemonError);
		expect(error).toStrictEqual(code('protocol'));
		expect((error as DaemonError).message).not.toContain('garbage');
	});

	it('fails for a script that does not exist, without quoting the path', async () => {
		const worker = createWorker({ script: `${WORKER}.missing` });
		const error = await worker.start().catch((caught: unknown) => caught as DaemonError);
		expect(error).toStrictEqual(code('spawn_failed'));
		expect((error as DaemonError).message).not.toContain('conformance');
	});

	it('fails for an interpreter that does not exist', async () => {
		await expect(createWorker({ python: `${WORKER}.missing` }).start()).rejects.toStrictEqual(code('spawn_failed'));
	});

	it.each([
		{ script: 'worker.py' },
		{ python: 'python3' },
		{ minPythonVersion: 'new' },
		{ maxConcurrent: 0 },
		{ requestTimeoutMs: -1 },
		{ startTimeoutMs: 2 ** 31 },
	])('rejects invalid options: %o', (options) => {
		expect(() => new PythonWorker({ script: WORKER, ...options })).toThrow(code('invalid_options') as Error);
	});
});

describe('environment', () => {
	it('passes the allow-list and env only, unless inheritEnv is set', async () => {
		vi.stubEnv('DAEMON_TEST_SECRET', 'secret');
		try {
			const limited = await createWorker({ env: { MINE: '1' } }).request<Record<string, string>>('env');
			expect(limited['DAEMON_TEST_SECRET']).toBeUndefined();
			expect(limited['MINE']).toBe('1');
			expect(limited['PYTHONUTF8']).toBe('1');
			const inherited = await createWorker({ inheritEnv: true }).request<Record<string, string>>('env');
			expect(inherited['DAEMON_TEST_SECRET']).toBe('secret');
		} finally {
			vi.unstubAllEnvs();
		}
	});
});

describe('stop', () => {
	it('ends a ready worker and is terminal', async () => {
		const exits: ExitInfo[] = [];
		const worker = createWorker({ onExit: (exit) => exits.push(exit) });
		await worker.start();
		const stopping = worker.stop();
		expect(worker.state).toBe('stopping');
		await stopping;
		await worker.stop();
		expect(worker.state).toBe('stopped');
		expect(exits).toStrictEqual([{ code: 0, signal: null, expected: true }]);
		await expect(worker.request('echo')).rejects.toStrictEqual(code('stopped'));
		await expect(worker.start()).rejects.toStrictEqual(code('stopped'));
	});

	it('delivers a reply that arrives while stopping and fails the queue', async () => {
		const worker = createWorker();
		await worker.start();
		const sent = worker.request('sleep', { ms: 200 });
		const queued = worker.request('echo');
		await delay(20);
		const stopped = worker.stop();
		await Promise.all([expect(queued).rejects.toStrictEqual(code('stopped')), expect(sent).resolves.toBe(200)]);
		await stopped;
	});

	it('interrupts a start', async () => {
		const worker = createWorker({ shutdownTimeoutMs: 100, env: { CONFORMANCE_START_DELAY_MS: '30000' } });
		const request = worker.request('echo');
		const started = worker.start();
		const stopped = worker.stop();
		await Promise.all([expect(request).rejects.toStrictEqual(code('stopped')), expect(started).rejects.toStrictEqual(code('stopped'))]);
		await stopped;
		expect(worker.state).toBe('stopped');
	});

	it('kills the whole tree when the worker does not end in time', async () => {
		const worker = createWorker({ shutdownTimeoutMs: 100, maxConcurrent: 2 });
		const grandchild = await worker.request<number>('spawn_child');
		expect(isAlive(grandchild)).toBe(true);
		const hung = expect(worker.request('sleep', { ms: 30_000 })).rejects.toStrictEqual(code('stopped'));
		await delay(50);
		await worker.stop();
		await hung;
		await vi.waitFor(() => expect(isAlive(grandchild)).toBe(false), { timeout: 5000 });
	});

	it('does not wait for a descendant that holds stderr after a clean exit', async () => {
		const worker = createWorker();
		const grandchild = await worker.request<number>('spawn_child');
		try {
			const started = Date.now();
			await worker.stop();
			expect(Date.now() - started).toBeLessThan(5000);
		} finally {
			if (isAlive(grandchild)) process.kill(grandchild);
		}
	});
});
