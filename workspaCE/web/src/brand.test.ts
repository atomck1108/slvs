import assert from 'node:assert/strict';
import { SELF_PROJECT, brandHref, switcherProjects } from './brand.ts';

const p = (id: string) => ({ id, name: id });

// Знак и надпись S.L.V.S. в шапке ведут в сам проект S.L.V.S., а не в задачи Redmine.
assert.equal(brandHref(['redmine-app', 'gearsmiths', 'kiosk', SELF_PROJECT]), '#/p/slvs');
// Проекта нет (панель без доски самой себя) — прежний адрес, а не пустая страница.
assert.equal(brandHref(['redmine-app', 'gearsmiths', 'kiosk']), '#/tasks');
// Пока список проектов не пришёл — не мигаем пустым проектом.
assert.equal(brandHref(null), '#/tasks');

// На ПК проект S.L.V.S. не висит в списке: вход в него — клик по знаку/надписи.
const list = [p('redmine-app'), p('gearsmiths'), p('kiosk'), p(SELF_PROJECT)];
assert.deepEqual(switcherProjects(list, { remote: false }).map((x) => x.id), ['redmine-app', 'gearsmiths', 'kiosk']);
// С телефона список не трогаем: там знак — только иконка, и проектом ходят из списка.
assert.deepEqual(switcherProjects(list, { remote: true }).map((x) => x.id), ['redmine-app', 'gearsmiths', 'kiosk', 'slvs']);

console.log('brand: ok');
