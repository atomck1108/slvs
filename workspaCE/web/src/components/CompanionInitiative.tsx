// «Инициатива» компаньона (настройки → Вид → Компаньон): сама заговаривает по поводу — тишина, время
// суток, доска, возвращение. Настройки на сервере (`companion/initiative.rs`), общие для устройств.
import { useEffect, useState } from 'react';

import type { CompanionSettings } from '../../../shared/types.ts';
import { initiativeConfig, type InitiativeConfig } from '../companion/initiative.ts';

type Minutes = 'gapMinutes' | 'silenceMinutes' | 'workMinutes' | 'awayMinutes';

const MINUTES: { key: Minutes; label: string; title: string }[] = [
  { key: 'gapMinutes', label: 'Не чаще раза в', title: 'Пауза между репликами инициативы, мин' },
  { key: 'silenceMinutes', label: 'Тишина', title: 'Владелец не пишет столько минут при открытом окне, мин' },
  { key: 'workMinutes', label: 'Агент работает дольше', title: 'Агент задачи работает дольше стольких минут, мин' },
  { key: 'awayMinutes', label: 'Отсутствие от', title: 'Окно было скрыто не меньше стольких минут, мин' },
];

/** Поле минут: сохраняется по уходу с поля или Enter. */
function MinutesField({ value, disabled, title, onSave }: { value: number; disabled: boolean; title: string; onSave: (v: number) => void }) {
  const [text, setText] = useState(String(value));
  useEffect(() => setText(String(value)), [value]);
  const commit = () => {
    const v = Number(text.replace(',', '.'));
    if (Number.isFinite(v) && v > 0 && v !== value) onSave(v);
    else setText(String(value));
  };
  return (
    <input
      className="companion-initiative-num"
      type="number"
      min={1}
      step={1}
      value={text}
      title={title}
      disabled={disabled}
      onChange={(e) => setText(e.target.value)}
      onBlur={commit}
      onKeyDown={(e) => {
        if (e.key === 'Enter') commit();
      }}
    />
  );
}

export function CompanionInitiative({ s, busy, onPatch }: { s: CompanionSettings; busy: boolean; onPatch: (p: Partial<InitiativeConfig>, ok: string) => void }) {
  const c = initiativeConfig(s);
  const off = busy || !c.enabled;
  const hours = Array.from({ length: 24 }, (_, h) => h);
  return (
    <div className="companion-initiative">
      <label className="check">
        <input type="checkbox" checked={c.enabled} disabled={busy} onChange={(e) => onPatch({ enabled: e.target.checked }, e.target.checked ? 'Инициатива включена' : 'Инициатива выключена')} />{' '}
        <b>Инициатива</b> — сама заговаривает: долгая тишина, приветствие по времени суток, агент долго работает, задача влита или упала, возвращение к окну
      </label>
      <p className="muted small">
        Только облачко, эмоция и движение (и голос, если он включён на устройстве). В ленту куратора не попадает и куратора не будит. Пока вы печатаете — молчит.
      </p>
      <div className="companion-row companion-initiative-row">
        {MINUTES.map((m) => (
          <label key={m.key}>
            {m.label}{' '}
            <MinutesField value={c[m.key]} disabled={off} title={m.title} onSave={(v) => onPatch({ [m.key]: v }, 'Инициатива: интервал сохранён')} />{' '}
            мин
          </label>
        ))}
      </div>
      <div className="companion-row companion-initiative-row">
        <label className="check">
          <input type="checkbox" checked={c.quietNight} disabled={off} onChange={(e) => onPatch({ quietNight: e.target.checked }, e.target.checked ? 'Ночью молчит' : 'Ночью говорит')} /> Ночью молчать
        </label>
        <label>
          с{' '}
          <select value={c.nightFrom} disabled={off || !c.quietNight} onChange={(e) => onPatch({ nightFrom: Number(e.target.value) }, 'Ночь: начало сохранено')}>
            {hours.map((h) => (
              <option key={h} value={h}>
                {h}:00
              </option>
            ))}
          </select>
        </label>
        <label>
          до{' '}
          <select value={c.nightTo} disabled={off || !c.quietNight} onChange={(e) => onPatch({ nightTo: Number(e.target.value) }, 'Ночь: конец сохранён')}>
            {hours.map((h) => (
              <option key={h} value={h}>
                {h}:00
              </option>
            ))}
          </select>
        </label>
      </div>
      <label className="check" title="Короткий запрос к дешёвой модели маршрутизатора (CLIProxy) со стилем куратора и персонажем; выключено — только встроенные фразы, без запросов">
        <input type="checkbox" checked={c.live} disabled={off} onChange={(e) => onPatch({ live: e.target.checked }, e.target.checked ? 'Живые реплики включены' : 'Живые реплики выключены')} /> Живые реплики — фразу
        пишет дешёвая модель в стиле персонажа и стиля общения куратора (иначе встроенные фразы, бесплатно)
      </label>
    </div>
  );
}
