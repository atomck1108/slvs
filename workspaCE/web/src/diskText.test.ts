import assert from 'node:assert/strict';
import { diskSize, lowBannerText, settingsPatch, type DiskCleanReport } from './diskText.ts';

const GB = 1024 ** 3;

assert.equal(diskSize(3.3 * GB), '3,3 ГБ');
assert.equal(diskSize(97 * 1024 * 1024), '97 МБ');

const report: DiskCleanReport = {
  at: '2026-11-23T10:00:00+07:00',
  reason: 'low',
  cache: { before: 10 * GB, after: 3 * GB, removed: ['slvs/slvs/tasks/a', 'slvs/slvs/tasks/b'], over: true },
  logs: { before: 0, after: 0, removed: ['desk-2026-11-01.log'], truncated: [] },
  freed: 7 * GB,
};

// Плашка — только при нехватке места; итог авточистки — в тексте.
assert.equal(lowBannerText({ low: false, free: 50 * GB, minFree: 3 * GB, lastClean: null }), null);
assert.match(lowBannerText({ low: true, free: 2 * GB, minFree: 3 * GB, lastClean: report }) ?? '', /Авточистка: освобождено 7,0 ГБ/);
assert.match(lowBannerText({ low: true, free: 2 * GB, minFree: 3 * GB, lastClean: { ...report, freed: 0 } }) ?? '', /удалять больше нечего/);

// Поля формы: запятая как точка, пустое и битое не уходят, дни и МБ — целые.
assert.deepEqual(settingsPatch({ buildCacheMaxGb: '6,5', logKeepDays: '14.4', logMaxMb: '', minFreeGb: 'abc' }), { buildCacheMaxGb: 6.5, logKeepDays: 14 });
assert.deepEqual(settingsPatch({ buildCacheMaxGb: '-1', logKeepDays: '7', logMaxMb: '300', minFreeGb: '0' }), { logKeepDays: 7, logMaxMb: 300, minFreeGb: 0 });
console.log('diskText: ok');
