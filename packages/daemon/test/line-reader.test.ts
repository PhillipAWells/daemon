import { describe, expect, it } from 'vitest';

import { LineReader } from '../src/line-reader.js';
import { ProtocolError } from '../src/protocol.js';
import { vectors } from './helpers.js';

interface Case {
	name: string;
	maxFrameBytes: number;
	chunksBase64: string[];
	frames: string[];
	error?: string;
}

describe('framing vectors', () => {
	it.each(vectors<Case[]>('framing.json'))('$name', ({ maxFrameBytes, chunksBase64, frames, error }) => {
		const lines: string[] = [];
		const reader = new LineReader(maxFrameBytes, (line) => lines.push(line.toString('utf8')));
		let code: string | undefined;
		try {
			for (const chunk of chunksBase64) reader.push(Buffer.from(chunk, 'base64'));
		} catch (caught) {
			code = (caught as ProtocolError).code;
		}
		expect(lines).toStrictEqual(frames);
		expect(code).toBe(error);
	});
});

describe('truncating reader', () => {
	it('cuts long lines and delivers the last one on flush', () => {
		const lines: string[] = [];
		const reader = new LineReader(4, (line) => lines.push(line.toString()), 'truncate');
		for (const chunk of ['abc', 'defgh', 'ij\nk\n', 'last']) reader.push(Buffer.from(chunk));
		reader.flush();
		expect(lines).toStrictEqual(['abcd', 'k', 'last']);
	});
});
