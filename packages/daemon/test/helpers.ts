import { execFileSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

import { PythonWorker, type PythonWorkerOptions } from '../src/index.js';

const path = (relative: string): string => fileURLToPath(new URL(`../../../${relative}`, import.meta.url));

export const WORKER = path('testdata/workers/conformance_worker.py');
export const PYTHON_SOURCES = path('python/src');

export const vectors = <T>(name: string): T => JSON.parse(readFileSync(path(`testdata/vectors/${name}`), 'utf8')) as T;

/** The first candidate that runs: some systems have placeholder commands on PATH. */
function locatePython(): string {
	for (const candidate of [process.env['PYTHON'], 'python3', 'python', 'py']) {
		if (!candidate) continue;
		try {
			return execFileSync(candidate, ['-c', 'import sys; print(sys.executable)'], { encoding: 'utf8', stdio: 'pipe' }).trim();
		} catch {
			// Try the next one.
		}
	}
	throw new Error('No Python found; set PYTHON');
}

export const PYTHON = locatePython();

const workers: PythonWorker[] = [];

export function createWorker(options: Partial<PythonWorkerOptions> = {}): PythonWorker {
	const worker = new PythonWorker({
		script: WORKER,
		python: PYTHON,
		...options,
		// The Rust and Python tests share the sources, so no bytecode is written beside them.
		env: { PYTHONPATH: PYTHON_SOURCES, PYTHONDONTWRITEBYTECODE: '1', ...options.env },
	});
	workers.push(worker);
	return worker;
}

export async function stopWorkers(): Promise<void> {
	await Promise.all(workers.splice(0).map((worker) => worker.stop()));
}
