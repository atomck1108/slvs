// Тесты id и названия нового проекта: `yarn test`.
import assert from 'node:assert/strict';
import { defaultCloneDir, nameFromSource, slug } from './projectSource.ts';

assert.equal(slug('Мой проект'), 'moi-proekt');
assert.equal(slug('  Hello, World!  '), 'hello-world');
assert.equal(slug('ъь'), 'project', 'кириллица без букв не даёт пустой id');
assert.ok(slug('я'.repeat(80)).length <= 40);
assert.ok(!slug('a'.repeat(39) + ' b').endsWith('-'));

assert.equal(nameFromSource('https://github.com/acme/widgets.git'), 'widgets');
assert.equal(nameFromSource('https://gitlab.example.org/group/sub/app/'), 'app');
assert.equal(nameFromSource('git@github.com:acme/widgets.git'), 'widgets');
assert.equal(nameFromSource('/home/me/Проекты/мой-репо/'), 'мой-репо');
assert.equal(nameFromSource('  '), '');
assert.equal(defaultCloneDir('git@gitlab.com:g/app.git'), '~/Projects/app');
