import { describe, expect, it } from 'vitest';

import * as daemon from '../src/index.js';

describe('public API', () => {
	it('exports exactly these names', () => {
		expect(Object.keys(daemon).sort()).toMatchSnapshot();
	});
});
