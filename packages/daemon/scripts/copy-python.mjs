// Copies the Python helper into dist/python/, so the published package carries it.
import { copyFileSync, mkdirSync, readdirSync } from 'node:fs';
import { join } from 'node:path';
import { fileURLToPath, URL } from 'node:url';

const source = fileURLToPath(new URL('../../../python/src/pawells_daemon/', import.meta.url));
const target = fileURLToPath(new URL('../dist/python/pawells_daemon/', import.meta.url));

mkdirSync(target, { recursive: true });
for (const name of readdirSync(source)) {
	if (name.endsWith('.py') || name === 'py.typed') copyFileSync(join(source, name), join(target, name));
}
