// Codec for protocol version 1. The rules are in SPEC.md in the repository root.
import type { RemoteError } from './errors.js';

export const DEFAULT_MAX_FRAME_BYTES = 8 * 1024 * 1024;

const MAX_PAYLOAD_DEPTH = 64;
const MAX_TEXT_DEPTH = 127;

const METHOD_PATTERN = /^[A-Za-z_][A-Za-z0-9_.-]{0,127}$/;
const CODE_PATTERN = /^[a-z][a-z0-9_]{0,63}$/;
// With the `u` flag a surrogate pair is one character, so only lone surrogates match.
const LONE_SURROGATE = /\p{Surrogate}/u;

export type Message =
	| { v: 1; type: 'ready'; python: string; helper: string }
	| { v: 1; type: 'request'; id: string; method: string; params?: unknown }
	| { v: 1; type: 'response'; id: string; result: unknown }
	| { v: 1; type: 'response'; id: string; error: RemoteError }
	| { v: 1; type: 'fatal'; error: RemoteError };

export type ProtocolErrorCode =
	'frame_too_large' | 'invalid_utf8' | 'invalid_json' | 'invalid_message' | 'unsupported_version' | 'unknown_type' | 'encode_error';

export class ProtocolError extends Error {
	public readonly code: ProtocolErrorCode;

	constructor(code: ProtocolErrorCode) {
		super(`Protocol error: ${code}.`);
		this.name = 'ProtocolError';
		this.code = code;
	}
}

const utf8 = new TextDecoder('utf-8', { fatal: true, ignoreBOM: true });

const isObject = (value: unknown): value is Record<string, unknown> => typeof value === 'object' && value !== null && !Array.isArray(value);

function isId(value: unknown): value is string {
	// The limit is in code points; the first test bounds the work of the second.
	return typeof value === 'string' && value.length > 0 && value.length <= 256 && [...value].length <= 128;
}

function readError(value: unknown): RemoteError {
	if (!isObject(value)) throw new ProtocolError('invalid_message');
	const { code, message } = value;
	if (typeof code !== 'string' || !CODE_PATTERN.test(code) || typeof message !== 'string') {
		throw new ProtocolError('invalid_message');
	}
	return Object.hasOwn(value, 'data') ? { code, message, data: value['data'] } : { code, message };
}

/** Validates a parsed frame and returns it with its known fields only. */
function readMessage(value: unknown): Message {
	if (!isObject(value) || !Object.hasOwn(value, 'v')) throw new ProtocolError('invalid_message');
	if (value['v'] !== 1) throw new ProtocolError('unsupported_version');
	const { type, id, method, python, helper } = value;
	switch (type) {
		case 'ready':
			if (typeof python !== 'string' || typeof helper !== 'string') break;
			return { v: 1, type, python, helper };
		case 'request':
			if (!isId(id) || typeof method !== 'string' || !METHOD_PATTERN.test(method)) break;
			return Object.hasOwn(value, 'params') ? { v: 1, type, id, method, params: value['params'] } : { v: 1, type, id, method };
		case 'response': {
			const hasResult = Object.hasOwn(value, 'result');
			if (!isId(id) || hasResult === Object.hasOwn(value, 'error')) break;
			return hasResult ? { v: 1, type, id, result: value['result'] } : { v: 1, type, id, error: readError(value['error']) };
		}
		case 'fatal':
			return { v: 1, type, error: readError(value['error']) };
		default:
			throw new ProtocolError(typeof type === 'string' ? 'unknown_type' : 'invalid_message');
	}
	throw new ProtocolError('invalid_message');
}

// A scan, not a regular expression: V8 overflows its stack on a string with millions of escapes.
function checkTextDepth(text: string): void {
	let depth = 0;
	let inString = false;
	for (let index = 0; index < text.length; index++) {
		const char = text[index];
		if (inString) {
			// Brackets inside strings are not counted, and an escaped quote does not end one.
			if (char === '\\') index++;
			else if (char === '"') inString = false;
		} else if (char === '"') {
			inString = true;
		} else if (char === '[' || char === '{') {
			if (++depth > MAX_TEXT_DEPTH) throw new ProtocolError('invalid_json');
		} else if (char === ']' || char === '}') {
			depth--;
		}
	}
}

/** Rejects what `JSON.parse` accepts but the protocol does not. The text depth bounds the recursion. */
function checkParsed(value: unknown): void {
	if (typeof value === 'string') {
		if (LONE_SURROGATE.test(value)) throw new ProtocolError('invalid_json');
	} else if (typeof value === 'number') {
		if (!Number.isFinite(value)) throw new ProtocolError('invalid_json');
	} else if (typeof value === 'object' && value !== null) {
		for (const [key, item] of Object.entries(value)) {
			checkParsed(key);
			checkParsed(item);
		}
	}
}

/** Decodes one line, without its line ending. */
export function decodeFrame(line: Uint8Array): Message {
	let text: string;
	try {
		text = utf8.decode(line);
	} catch {
		throw new ProtocolError('invalid_utf8');
	}
	checkTextDepth(text);
	let value: unknown;
	try {
		value = JSON.parse(text);
	} catch {
		// The parser's message quotes the frame, so it is not kept.
		throw new ProtocolError('invalid_json');
	}
	checkParsed(value);
	return readMessage(value);
}

/**
 * `JSON.stringify` with the protocol's limits. Returns undefined for a value that JSON
 * leaves out, such as a function.
 */
function encodePayload(payload: unknown): string | undefined {
	const depths = new WeakMap<object, number>();
	function check(this: unknown, key: string, value: unknown): unknown {
		if (LONE_SURROGATE.test(key)) throw new ProtocolError('encode_error');
		if (typeof value === 'string') {
			if (LONE_SURROGATE.test(value)) throw new ProtocolError('encode_error');
		} else if (typeof value === 'number') {
			// From 1e21 on, numbers are written with an exponent and read back as floats.
			const unsafeInteger = Number.isInteger(value) && !Number.isSafeInteger(value) && Math.abs(value) < 1e21;
			if (!Number.isFinite(value) || unsafeInteger) throw new ProtocolError('encode_error');
		} else if (typeof value === 'object' && value !== null) {
			const depth = (depths.get(this as object) ?? 0) + 1;
			if (depth > MAX_PAYLOAD_DEPTH) throw new ProtocolError('encode_error');
			depths.set(value, depth);
		} else if (Array.isArray(this) && (value === undefined || typeof value === 'function' || typeof value === 'symbol')) {
			// JSON would silently write null.
			throw new ProtocolError('encode_error');
		}
		return value;
	}
	try {
		return JSON.stringify(payload, check);
	} catch {
		// A BigInt, a cycle or a throwing toJSON. Their messages can quote the value.
		throw new ProtocolError('encode_error');
	}
}

/** Adds `name` to the encoded object `head`. An undefined payload is left out. */
function withPayload(head: string, name: string, payload: unknown, required: boolean): string {
	const json = payload === undefined ? undefined : encodePayload(payload);
	if (json === undefined) {
		if (required || payload !== undefined) throw new ProtocolError('encode_error');
		return head;
	}
	return `${head.slice(0, -1)},"${name}":${json}}`;
}

function serialize(message: Message): string {
	switch (message.type) {
		case 'ready':
			return encodePayload(message) as string;
		case 'request':
			return withPayload(
				JSON.stringify({ v: 1, type: 'request', id: message.id, method: message.method }),
				'params',
				message.params,
				false,
			);
		case 'response':
		case 'fatal': {
			const head = JSON.stringify(message.type === 'fatal' ? { v: 1, type: 'fatal' } : { v: 1, type: 'response', id: message.id });
			if (!('error' in message)) return withPayload(head, 'result', message.result, true);
			const { code, message: text, data } = message.error;
			const error = withPayload(encodePayload({ code, message: text }) as string, 'data', data, false);
			return `${head.slice(0, -1)},"error":${error}}`;
		}
	}
}

/** Encodes a message as one line, without the LF. */
export function encodeFrame(message: Message, maxFrameBytes: number = DEFAULT_MAX_FRAME_BYTES): Buffer {
	const checked = readMessage(message);
	if ('id' in checked && LONE_SURROGATE.test(checked.id)) throw new ProtocolError('encode_error');
	const frame = Buffer.from(serialize(checked), 'utf8');
	if (frame.length > maxFrameBytes) throw new ProtocolError('frame_too_large');
	return frame;
}
