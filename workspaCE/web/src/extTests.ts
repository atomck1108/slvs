// Тесты необязательной папки `private/` (её нет в публичной сборке): `yarn test` запускает их
// последним шагом. Папки нет — проходит без тестов.
import { existsSync, readdirSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const dir = join(dirname(fileURLToPath(import.meta.url)), 'private');
const files = existsSync(dir)
  ? (readdirSync(dir, { recursive: true }) as string[]).filter((f) => f.endsWith('.test.ts')).sort()
  : [];
for (const f of files) await import(pathToFileURL(join(dir, f)).href);
