import type { ChildProcessWithoutNullStreams } from 'node:child_process';
import { statSync } from 'node:fs';
import { isAbsolute } from 'node:path';
import { fileURLToPath } from 'node:url';

import { DaemonError } from './errors.js';
import { LineReader } from './line-reader.js';
import { killTree, spawnWorker } from './process.js';
import { decodeFrame, DEFAULT_MAX_FRAME_BYTES, encodeFrame, ProtocolError, type Message } from './protocol.js';
import { buildEnvironment, findPython, meetsVersion, parseVersion } from './python.js';

const STDERR_TAIL_LINES = 50;
const STDERR_LINE_BYTES = 8 * 1024;
// How long after the exit of the worker its pipes may stay open, held by its descendants.
const DRAIN_MS = 1000;
const MAX_TIMER_MS = 2 ** 31 - 1;

export interface PythonWorkerOptions {
	/** Absolute path of the worker script. */
	script: string;
	/** Arguments of the script. */
	args?: string[];
	/** Absolute path of the interpreter. Without it, `PATH` is searched. */
	python?: string;
	/** Working directory of the worker. */
	cwd?: string;
	/** Variables added to the worker's environment. */
	env?: Record<string, string>;
	/** Copy the whole environment of this process instead of the allow-list. */
	inheritEnv?: boolean;
	/** Put the Python helper shipped with this package first on `PYTHONPATH`. */
	bundledHelper?: boolean;
	minPythonVersion?: string;
	startTimeoutMs?: number;
	requestTimeoutMs?: number;
	shutdownTimeoutMs?: number;
	/** Requests in flight at once. */
	maxConcurrent?: number;
	/** Requests waiting for a free slot. */
	maxQueued?: number;
	maxFrameBytes?: number;
	/** Kill the worker when a request times out. It restarts on the next request. */
	killOnTimeout?: boolean;
	/** Called for each line the worker writes to stderr, cut at 8 KiB. */
	onStderr?: (line: string) => void;
	/** Called once for each worker process that ends. */
	onExit?: (exit: ExitInfo) => void;
}

export interface RequestOptions {
	timeoutMs?: number;
	/** Stops waiting for the result. The worker is not told and finishes the work. */
	signal?: AbortSignal;
}

export type WorkerState = 'idle' | 'starting' | 'ready' | 'stopping' | 'stopped';

export interface ExitInfo {
	code: number | null;
	signal: NodeJS.Signals | null;
	/** True if the exit followed {@link PythonWorker.stop}. */
	expected: boolean;
}

interface Pending {
	resolve(value: unknown): void;
	reject(error: DaemonError): void;
}

interface Session {
	child: ChildProcessWithoutNullStreams;
	pending: Map<string, Pending>;
	isReady: boolean;
	isFailed: boolean;
	isExpected: boolean;
	ready: Promise<void>;
	settleReady(error?: DaemonError): void;
	closed: Promise<void>;
}

interface Waiter {
	grant(): void;
	reject(error: DaemonError): void;
}

const stoppedError = (): DaemonError => new DaemonError('stopped', 'The worker has been stopped.');
const abortedError = (): DaemonError => new DaemonError('aborted', 'The request was aborted.');
const invalid = (option: string): DaemonError => new DaemonError('invalid_options', `Invalid option: ${option}.`);

function checkInteger(name: string, value: number, minimum: number, maximum: number = Number.MAX_SAFE_INTEGER): number {
	if (!Number.isInteger(value) || value < minimum || value > maximum) throw invalid(name);
	return value;
}

/** Rejects with `aborted` as soon as `signal` fires; `promise` goes on. */
function abortable<T>(promise: Promise<T>, signal: AbortSignal | undefined): Promise<T> {
	if (signal === undefined) return promise;
	return new Promise<T>((resolve, reject) => {
		const abort = (): void => reject(abortedError());
		if (signal.aborted) abort();
		else signal.addEventListener('abort', abort, { once: true });
		promise.then(resolve, reject).finally(() => signal.removeEventListener('abort', abort));
	});
}

/** Calls a callback of the application, whose errors must not break the worker. */
function notify<T>(callback: ((value: T) => void) | undefined, value: T): void {
	try {
		callback?.(value);
	} catch {
		// Ignored: it would surface inside the handling of the worker's streams.
	}
}

/** A Python process that answers requests. It starts on first use and again after a crash. */
export class PythonWorker {
	private readonly options: Required<Omit<PythonWorkerOptions, 'python' | 'cwd' | 'onStderr' | 'onExit'>> &
		Pick<PythonWorkerOptions, 'python' | 'cwd' | 'onStderr' | 'onExit'>;
	private session: Session | undefined;
	/** Every process that has not ended yet, including those already given up. */
	private readonly live = new Set<Session>();
	private readonly waiters: Waiter[] = [];
	private active = 0;
	private nextId = 0;
	private stopping: Promise<void> | undefined;
	private isStopped = false;
	private readonly tail: string[] = [];

	constructor(options: PythonWorkerOptions) {
		const resolved: PythonWorker['options'] = {
			script: options.script,
			args: [],
			env: {},
			inheritEnv: false,
			bundledHelper: true,
			minPythonVersion: '3.11',
			startTimeoutMs: 30_000,
			requestTimeoutMs: 60_000,
			shutdownTimeoutMs: 5000,
			maxConcurrent: 1,
			maxQueued: 1000,
			maxFrameBytes: DEFAULT_MAX_FRAME_BYTES,
			killOnTimeout: false,
			...Object.fromEntries(Object.entries(options).filter(([, value]) => value !== undefined)),
		};
		if (typeof resolved.script !== 'string' || !isAbsolute(resolved.script)) throw invalid('script');
		if (resolved.python !== undefined && !isAbsolute(resolved.python)) throw invalid('python');
		if (parseVersion(resolved.minPythonVersion) === undefined) throw invalid('minPythonVersion');
		checkInteger('startTimeoutMs', resolved.startTimeoutMs, 1, MAX_TIMER_MS);
		checkInteger('requestTimeoutMs', resolved.requestTimeoutMs, 1, MAX_TIMER_MS);
		checkInteger('shutdownTimeoutMs', resolved.shutdownTimeoutMs, 0, MAX_TIMER_MS);
		checkInteger('maxConcurrent', resolved.maxConcurrent, 1);
		checkInteger('maxQueued', resolved.maxQueued, 0);
		checkInteger('maxFrameBytes', resolved.maxFrameBytes, 1);
		this.options = resolved;
	}

	public get state(): WorkerState {
		if (this.isStopped) return 'stopped';
		if (this.stopping) return 'stopping';
		if (!this.session) return 'idle';
		return this.session.isReady ? 'ready' : 'starting';
	}

	/** The last 50 lines of the workers' stderr. It can contain secrets. */
	public get stderrTail(): string[] {
		return [...this.tail];
	}

	/** Starts the worker unless it is running, and waits until it is ready. */
	public async start(): Promise<void> {
		if (this.stopping) throw stoppedError();
		this.session ??= this.launch();
		return this.session.ready;
	}

	/** Calls a method of the worker, starting it if needed. */
	public async request<R = unknown>(method: string, params?: unknown, options: RequestOptions = {}): Promise<R> {
		const { signal } = options;
		if (this.stopping) throw stoppedError();
		if (signal?.aborted) throw abortedError();
		const timeoutMs = checkInteger('timeoutMs', options.timeoutMs ?? this.options.requestTimeoutMs, 1, MAX_TIMER_MS);
		const id = String(++this.nextId);
		// Encoded now, so that bad params fail at once and later changes to them are not sent.
		const frame = this.encode(id, method, params);
		await this.acquire(signal);
		try {
			await abortable(this.start(), signal);
			return (await this.send(id, frame, timeoutMs, signal)) as R;
		} finally {
			this.release();
		}
	}

	/** Ends the worker and fails what it has not answered. The object cannot be used again. */
	public stop(): Promise<void> {
		this.stopping ??= this.shutdown();
		return this.stopping;
	}

	private encode(id: string, method: string, params: unknown): Buffer {
		try {
			return encodeFrame({ v: 1, type: 'request', id, method, params }, this.options.maxFrameBytes);
		} catch (error) {
			if (!(error instanceof ProtocolError)) throw error;
			if (error.code === 'frame_too_large') {
				throw new DaemonError('frame_too_large', 'The request is larger than the frame limit.');
			}
			throw new DaemonError('encode', 'The method name or the params cannot be encoded.');
		}
	}

	/** Takes a concurrency slot, waiting in order for a free one. */
	private acquire(signal: AbortSignal | undefined): Promise<void> {
		if (this.active < this.options.maxConcurrent) {
			this.active++;
			return Promise.resolve();
		}
		if (this.waiters.length >= this.options.maxQueued) {
			return Promise.reject(new DaemonError('queue_full', 'Too many requests are waiting.'));
		}
		return new Promise<void>((resolve, reject) => {
			const done = (): void => signal?.removeEventListener('abort', abort);
			const waiter: Waiter = {
				grant: () => {
					done();
					resolve();
				},
				reject: (error) => {
					done();
					reject(error);
				},
			};
			const abort = (): void => {
				this.waiters.splice(this.waiters.indexOf(waiter), 1);
				reject(abortedError());
			};
			signal?.addEventListener('abort', abort, { once: true });
			this.waiters.push(waiter);
		});
	}

	private release(): void {
		// A waiter takes over the slot, so the count never drops in between.
		const next = this.waiters.shift();
		if (next) next.grant();
		else this.active--;
	}

	private send(id: string, frame: Buffer, timeoutMs: number, signal: AbortSignal | undefined): Promise<unknown> {
		const session = this.session;
		if (this.stopping) return Promise.reject(stoppedError());
		if (signal?.aborted) return Promise.reject(abortedError());
		if (!session?.isReady) return Promise.reject(new DaemonError('worker_exited', 'The worker ended before the request was sent.'));

		return new Promise((resolve, reject) => {
			const finish = (): void => {
				session.pending.delete(id);
				clearTimeout(timer);
				signal?.removeEventListener('abort', abort);
			};
			const pending: Pending = {
				resolve: (value) => {
					finish();
					resolve(value);
				},
				reject: (error) => {
					finish();
					reject(error);
				},
			};
			const abort = (): void => pending.reject(abortedError());
			session.pending.set(id, pending);
			signal?.addEventListener('abort', abort, { once: true });
			session.child.stdin.write(frame);
			session.child.stdin.write('\n');
			const timer = setTimeout(() => {
				pending.reject(new DaemonError('request_timeout', 'The request timed out.'));
				if (this.options.killOnTimeout) {
					this.fail(session, new DaemonError('worker_exited', 'The worker was killed because another request timed out.'));
				}
			}, timeoutMs);
		});
	}

	private launch(): Session {
		const { script, args, cwd, env, inheritEnv, bundledHelper, maxFrameBytes, startTimeoutMs } = this.options;
		let child: ChildProcessWithoutNullStreams;
		try {
			if (!statSync(script).isFile()) throw new DaemonError('spawn_failed', 'The script is not a file.');
			const environment = buildEnvironment({
				parent: process.env,
				env,
				inheritEnv,
				maxFrameBytes,
				helperPath: bundledHelper ? fileURLToPath(new URL('./python', import.meta.url)) : undefined,
			});
			const python = this.options.python ?? findPython(process.env);
			child = spawnWorker(python, [script, ...args], { cwd, env: environment });
		} catch (error) {
			if (error instanceof DaemonError) throw error;
			// System messages quote paths and values, so only the fact is reported.
			throw new DaemonError('spawn_failed', 'The worker could not be started.');
		}

		let settleReady!: (error?: DaemonError) => void;
		const ready = new Promise<void>((resolve, reject) => {
			settleReady = (error) => (error ? reject(error) : resolve());
		});
		// Every caller of start() sees the rejection; this covers a start nobody waits for.
		ready.catch(() => {});
		let settleClosed!: () => void;
		const closed = new Promise<void>((resolve) => {
			settleClosed = resolve;
		});
		const session: Session = {
			child,
			pending: new Map(),
			isReady: false,
			isFailed: false,
			isExpected: false,
			ready,
			settleReady,
			closed,
		};
		this.live.add(session);

		const startTimer = setTimeout(
			() => this.fail(session, new DaemonError('start_timeout', 'The worker was not ready in time.')),
			startTimeoutMs,
		);
		ready.then(
			() => clearTimeout(startTimer),
			() => clearTimeout(startTimer),
		);

		const frames = new LineReader(maxFrameBytes, (line) => {
			if (!session.isFailed) this.receive(session, decodeFrame(line));
		});
		child.stdout.on('data', (chunk: Buffer) => {
			if (session.isFailed) return;
			try {
				frames.push(chunk);
			} catch (error) {
				// The output is untrusted, so no failure to read it may crash the host.
				const detail = error instanceof ProtocolError ? ` (${error.code})` : '';
				this.fail(session, new DaemonError('protocol', `The worker sent an invalid frame${detail}.`));
			}
		});

		const stderr = new LineReader(
			STDERR_LINE_BYTES,
			(line) => {
				const text = line.toString('utf8');
				this.tail.push(text);
				if (this.tail.length > STDERR_TAIL_LINES) this.tail.shift();
				notify(this.options.onStderr, text);
			},
			'truncate',
		);
		child.stderr.on('data', (chunk: Buffer) => stderr.push(chunk));

		// A broken pipe is reported by the end of the process.
		child.stdin.on('error', () => {});
		child.stdout.on('error', () => {});
		child.stderr.on('error', () => {});

		let spawned = false;
		child.on('spawn', () => {
			spawned = true;
		});
		child.on('error', () => {
			if (!spawned) this.fail(session, new DaemonError('spawn_failed', 'The worker could not be started.'));
		});

		let drainTimer: NodeJS.Timeout | undefined;
		child.on('exit', () => {
			drainTimer = setTimeout(() => {
				child.stdout.destroy();
				child.stderr.destroy();
			}, DRAIN_MS);
		});
		// Not `exit`: stdout can still hold responses then.
		child.on('close', (code, signal) => {
			clearTimeout(drainTimer);
			stderr.flush();
			this.live.delete(session);
			const error = session.isExpected ? stoppedError() : new DaemonError('worker_exited', 'The worker exited.');
			this.discard(session, error);
			settleClosed();
			if (spawned) notify(this.options.onExit, { code, signal, expected: session.isExpected });
		});

		return session;
	}

	private receive(session: Session, message: Message): void {
		if (message.type === 'fatal') {
			const { error } = message;
			this.fail(
				session,
				error.code === 'dependency_missing'
					? new DaemonError('dependency_missing', 'The worker is missing a dependency.', error)
					: new DaemonError('protocol', `The worker reported a fatal error (${error.code}).`, error),
			);
			return;
		}
		if (message.type === 'ready' && !session.isReady) {
			if (!meetsVersion(message.python, this.options.minPythonVersion)) {
				this.fail(session, new DaemonError('python_version', `Python ${this.options.minPythonVersion} or later is required.`));
				return;
			}
			session.isReady = true;
			session.settleReady();
			return;
		}
		if (message.type !== 'response' || !session.isReady) {
			this.fail(session, new DaemonError('protocol', 'The worker sent an unexpected frame.'));
			return;
		}
		const pending = session.pending.get(message.id);
		// Without a pending request this is a late reply.
		if (!pending) return;
		if ('error' in message) {
			const { error } = message;
			pending.reject(new DaemonError('remote', `The worker returned an error (${error.code}).`, error));
		} else {
			pending.resolve(message.result);
		}
	}

	/** Fails the start and every sent request, and forgets the session. */
	private discard(session: Session, error: DaemonError): void {
		session.isFailed = true;
		if (this.session === session) this.session = undefined;
		session.settleReady(error);
		for (const pending of [...session.pending.values()]) pending.reject(error);
	}

	private fail(session: Session, error: DaemonError): void {
		if (session.isFailed) return;
		this.discard(session, error);
		killTree(session.child);
	}

	private async shutdown(): Promise<void> {
		for (const waiter of this.waiters.splice(0)) waiter.reject(stoppedError());
		// A start in progress is over; requests already sent may still be answered.
		this.session?.settleReady(stoppedError());
		await Promise.all(
			[...this.live].map(async (session) => {
				session.isExpected = true;
				session.child.stdin.end();
				const timer = setTimeout(() => killTree(session.child), this.options.shutdownTimeoutMs);
				await session.closed;
				clearTimeout(timer);
			}),
		);
		this.isStopped = true;
	}
}
