// «Что я о тебе помню» (настройки → Вид): факты о хозяине, которые куратор записал в свои записки
// (раздел «О хозяине», `companion/owner.rs`) — список по проектам, правка, удаление, «Забыть всё».
// Второго хранилища нет: правка здесь — правка записок куратора.
import { useEffect, useState } from 'react';

import type { OwnerMemory } from '../../../shared/types.ts';
import { api, errorText, useApi, useDeskEvents } from '../api.ts';
import { daysUntil } from '../companion/initiative.ts';
import { useDesk } from '../desk.ts';

type Fact = OwnerMemory['projects'][number]['facts'][number];

/** Когда событие: рядом — относительно («через 3 дн.», «вчера»), дальше — «20.12»; без даты — `null`. */
export function dateLabel(date: string | null, now = Date.now()): string | null {
  const d = daysUntil(date, now);
  const m = date ? /^\d{4}-(\d{2})-(\d{2})$/.exec(date) : null;
  if (d === null || !m) return null;
  if (d === 0) return 'сегодня';
  if (d === 1) return 'завтра';
  if (d === -1) return 'вчера';
  if (Math.abs(d) <= 30) return d > 0 ? `через ${d} дн.` : `${-d} дн. назад`;
  return `${m[2]}.${m[1]}`;
}

function FactRow({ fact, busy, max, onSave, onDelete }: { fact: Fact; busy: boolean; max: number; onSave: (text: string) => void; onDelete: () => void }) {
  const [edit, setEdit] = useState<string | null>(null);
  const date = dateLabel(fact.date);
  if (edit !== null) {
    const save = () => (edit.trim() && edit.trim() !== fact.text ? onSave(edit.trim()) : setEdit(null));
    return (
      <li className="companion-fact editing">
        <input
          value={edit}
          maxLength={max}
          autoFocus
          aria-label="Факт"
          onChange={(e) => setEdit(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === 'Enter') save();
            if (e.key === 'Escape') setEdit(null);
          }}
        />
        <button
          className="btn small"
          disabled={busy}
          onClick={save}
        >
          Сохранить
        </button>
        <button
          className="btn small ghost"
          disabled={busy}
          onClick={() => setEdit(null)}
        >
          Отмена
        </button>
      </li>
    );
  }
  return (
    <li className="companion-fact">
      <span>
        {fact.text}
        {date && (
          <span
            className="chip companion-fact-date"
            title={fact.date ?? undefined}
          >
            {date}
          </span>
        )}
      </span>
      <button
        className="btn small ghost"
        disabled={busy}
        title="Править"
        onClick={() => setEdit(fact.text)}
      >
        Править
      </button>
      <button
        className="btn small ghost"
        disabled={busy}
        title="Забыть этот факт"
        aria-label={`Забыть: ${fact.text}`}
        onClick={onDelete}
      >
        ×
      </button>
    </li>
  );
}

export function CompanionMemory() {
  const [tick, setTick] = useState(0);
  useDeskEvents((e) => {
    if (e.type === 'companion-changed') setTick((t) => t + 1);
  });
  const live = useApi<OwnerMemory>('/api/companion/memory', tick);
  const [local, setLocal] = useState<OwnerMemory | null>(null);
  // Свежий список с сервера (куратор записал факт) сменяет ответ последней правки.
  useEffect(() => setLocal(null), [live.data]);
  const m = local ?? live.data;
  const [busy, setBusy] = useState(false);
  const [draft, setDraft] = useState('');
  const [target, setTarget] = useState('');
  const { notify } = useDesk();

  const run = async (what: () => Promise<OwnerMemory>, ok: string): Promise<boolean> => {
    setBusy(true);
    try {
      setLocal(await what());
      notify(ok, 'ok');
      return true;
    } catch (e) {
      notify(errorText(e), 'error');
      return false;
    } finally {
      setBusy(false);
    }
  };
  const edit = (body: Record<string, unknown>, ok: string) => run(() => api<OwnerMemory>('/api/companion/memory', { json: body }), ok);

  if (!m) return <section className="card">{live.error ? <div className="banner">{live.error}</div> : <p className="muted small">Загружаю…</p>}</section>;
  const withFacts = m.projects.filter((p) => p.facts.length > 0);
  const many = m.projects.length > 1;
  const project = target || m.projects[0]?.id || '';
  return (
    <section className="card companion-memory">
      <div className="card-title">Что я о тебе помню</div>
      <p className="muted small">
        Куратор записывает сюда то, что вы рассказали о себе: имя, что любите, планы, важные даты. Компаньон опирается на это в разговоре и иногда сам вспоминает («как
        прошёл концерт?»). Хранится в записках куратора проекта, в сборки и журналы не попадает. Удалённое куратор не вспоминает.
      </p>
      {m.total === 0 && <p className="muted">Пока ничего не помню. Расскажите о себе в чате куратора.</p>}
      {withFacts.map((p) => (
        <div key={p.id}>
          {many && <div className="companion-memory-project">{p.name}</div>}
          <ul className="companion-facts">
            {p.facts.map((f, i) => (
              <FactRow
                key={`${i}:${f.text}`}
                fact={f}
                busy={busy}
                max={m.maxFact}
                onSave={(text) => void edit({ project: p.id, index: i, old: f.text, text }, 'Факт исправлен')}
                onDelete={() => void edit({ project: p.id, index: i, old: f.text, text: '' }, 'Факт забыт')}
              />
            ))}
          </ul>
        </div>
      ))}
      <div className="companion-row">
        <input
          className="companion-memory-new"
          value={draft}
          maxLength={m.maxFact}
          placeholder="Добавить факт: «20.12 — концерт», «пью чай без сахара»"
          aria-label="Новый факт"
          onChange={(e) => setDraft(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === 'Enter' && draft.trim()) void edit({ project, text: draft }, 'Запомнила').then((ok) => ok && setDraft(''));
          }}
        />
        {many && (
          <select
            value={project}
            aria-label="Проект"
            onChange={(e) => setTarget(e.target.value)}
          >
            {m.projects.map((p) => (
              <option
                key={p.id}
                value={p.id}
              >
                {p.name}
              </option>
            ))}
          </select>
        )}
        <button
          className="btn small"
          disabled={busy || !draft.trim() || !project}
          onClick={() => void edit({ project, text: draft }, 'Запомнила').then((ok) => ok && setDraft(''))}
        >
          Запомнить
        </button>
        <button
          className="btn small danger"
          disabled={busy || m.total === 0}
          onClick={() => {
            if (confirm('Забыть всё, что компаньон знает о вас? Факты удалятся из записок куратора во всех проектах.'))
              void run(() => api<OwnerMemory>('/api/companion/memory', { method: 'DELETE' }), 'Всё забыто');
          }}
        >
          Забыть всё
        </button>
      </div>
    </section>
  );
}
