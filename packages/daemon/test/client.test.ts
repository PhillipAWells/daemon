import { afterEach, describe, expect, it, vi } from 'vitest';

import type * as protocol from '../src/protocol.js';
import { createWorker, stopWorkers } from './helpers.js';

// Makes the decoder fail with an error that is not a ProtocolError for one marked reply.
vi.mock('../src/protocol.js', async (importOriginal) => {
	const actual = await importOriginal<typeof protocol>();
	return {
		...actual,
		decodeFrame: (line: Uint8Array) => {
			if (Buffer.from(line).includes('decoder-bomb')) throw new RangeError('Maximum call stack size exceeded');
			return actual.decodeFrame(line);
		},
	};
});

afterEach(stopWorkers);

describe('a reply the decoder cannot handle', () => {
	it('fails the session with protocol instead of crashing the host', async () => {
		const worker = createWorker();
		await expect(worker.request('echo', 'decoder-bomb')).rejects.toMatchObject({ name: 'DaemonError', code: 'protocol' });
		await expect(worker.request('echo', 1)).resolves.toBe(1);
	});
});
