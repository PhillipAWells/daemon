import { ProtocolError } from './protocol.js';

const LF = 0x0a;
const CR = 0x0d;

/**
 * Splits a byte stream on LF only; Node's `readline` also splits on U+2028 and U+2029.
 * It never holds more than `maxBytes` of a line.
 */
export class LineReader {
	private parts: Uint8Array[] = [];
	private size = 0;

	constructor(
		private readonly maxBytes: number,
		private readonly onLine: (line: Buffer) => void,
		/** `fail` rejects an oversize line; `truncate` delivers its start and drops the rest. */
		private readonly overflow: 'fail' | 'truncate' = 'fail',
	) {}

	public push(chunk: Uint8Array): void {
		let start = 0;
		while (start <= chunk.length) {
			const end = chunk.indexOf(LF, start);
			const stop = end < 0 ? chunk.length : end;
			const room = this.maxBytes - this.size;
			if (stop - start > room && this.overflow === 'fail') {
				this.reset();
				throw new ProtocolError('frame_too_large');
			}
			const part = chunk.subarray(start, start + Math.min(stop - start, room));
			if (part.length > 0) {
				this.parts.push(part);
				this.size += part.length;
			}
			if (end < 0) return;
			this.emit();
			start = end + 1;
		}
	}

	/** Delivers a last line that has no LF. Protocol streams discard it instead. */
	public flush(): void {
		this.emit();
	}

	private emit(): void {
		let line = Buffer.concat(this.parts);
		this.reset();
		if (line[line.length - 1] === CR) line = line.subarray(0, -1);
		if (line.length > 0) this.onLine(line);
	}

	private reset(): void {
		this.parts = [];
		this.size = 0;
	}
}
