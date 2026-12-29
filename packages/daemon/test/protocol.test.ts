import { describe, expect, it } from 'vitest';

import { decodeFrame, encodeFrame, ProtocolError, type Message } from '../src/protocol.js';
import { vectors } from './helpers.js';

interface Vectors {
	decode: { name: string; line?: string; lineBase64?: string; message?: Message; error?: string }[];
	encode: { name: string; message: Message; error?: string }[];
}

const { decode, encode } = vectors<Vectors>('protocol.json');

function codeOf(action: () => unknown): string | undefined {
	try {
		action();
	} catch (error) {
		if (error instanceof ProtocolError) return error.code;
		throw error;
	}
	return undefined;
}

const response = (result: unknown): Message => ({ v: 1, type: 'response', id: '1', result });

describe('decode vectors', () => {
	it.each(decode)('$name', ({ line, lineBase64, message, error }) => {
		const bytes = line === undefined ? Buffer.from(lineBase64 as string, 'base64') : Buffer.from(line, 'utf8');
		if (error) expect(codeOf(() => decodeFrame(bytes))).toBe(error);
		else expect(decodeFrame(bytes)).toStrictEqual(message);
	});
});

describe('encode vectors', () => {
	it.each(encode)('$name', ({ message, error }) => {
		if (error) expect(codeOf(() => encodeFrame(message))).toBe(error);
		else expect(decodeFrame(encodeFrame(message))).toStrictEqual(message);
	});
});

describe('decodeFrame', () => {
	it('decodes a string with millions of escapes', () => {
		const count = 4_000_000;
		const line = Buffer.from(`{"v":1,"type":"response","id":"1","result":"${'\\n'.repeat(count)}"}`);
		expect(decodeFrame(line)).toStrictEqual(response('\n'.repeat(count)));
	});

	it('does not count brackets after an escaped quote inside a string', () => {
		const text = `"\\${'['.repeat(200)}`;
		expect(decodeFrame(encodeFrame(response(text)))).toStrictEqual(response(text));
	});
});

describe('encodeFrame', () => {
	const circular: unknown[] = [];
	circular.push(circular);

	it.each([
		['NaN', NaN],
		['Infinity', [Infinity]],
		['a lone surrogate', '\ud800'],
		['a lone surrogate in a key', { '\udc00': 1 }],
		['a BigInt', 1n],
		['a cycle', circular],
		['undefined in an array', [undefined]],
		['a function as a result', () => 1],
		[
			'a throwing toJSON',
			{
				toJSON: () => {
					throw new Error('secret');
				},
			},
		],
	])('rejects %s', (_name, value) => {
		expect(codeOf(() => encodeFrame(response(value)))).toBe('encode_error');
	});

	it('follows JSON for dropped properties, toJSON and large floats', () => {
		const frame = encodeFrame(response({ a: undefined, b: new Date(0), c: 1e300 }));
		expect(decodeFrame(frame)).toStrictEqual(response({ b: '1970-01-01T00:00:00.000Z', c: 1e300 }));
	});

	it('omits undefined params', () => {
		expect(encodeFrame({ v: 1, type: 'request', id: '1', method: 'a', params: undefined }).toString()).toBe(
			'{"v":1,"type":"request","id":"1","method":"a"}',
		);
	});

	it('applies the size limit', () => {
		expect(codeOf(() => encodeFrame(response('x'.repeat(100)), 64))).toBe('frame_too_large');
	});
});
