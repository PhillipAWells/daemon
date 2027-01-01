/** Why a {@link DaemonError} was raised. */
export type DaemonErrorCode =
	| 'invalid_options'
	| 'python_not_found'
	| 'python_version'
	| 'spawn_failed'
	| 'start_timeout'
	| 'dependency_missing'
	| 'protocol'
	| 'encode'
	| 'frame_too_large'
	| 'request_timeout'
	| 'aborted'
	| 'queue_full'
	| 'worker_exited'
	| 'stopped'
	| 'remote';

/** The error object a worker sent. `message` and `data` are untrusted and can quote request data. */
export interface RemoteError {
	code: string;
	message: string;
	data?: unknown;
}

/**
 * The error of this package. Its `message` never contains worker output, environment values
 * or request data.
 */
export class DaemonError extends Error {
	public readonly code: DaemonErrorCode;

	/** What the worker sent, for `remote`, `dependency_missing` and some `protocol` errors. */
	public readonly remote?: RemoteError;

	constructor(code: DaemonErrorCode, message: string, remote?: RemoteError) {
		super(message);
		this.name = 'DaemonError';
		this.code = code;
		if (remote !== undefined) this.remote = remote;
	}
}
