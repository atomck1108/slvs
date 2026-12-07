import { useEffect, useRef, useState } from 'react';
import type { CompanionItem, CompanionSettings } from '../../../shared/types.ts';
import { api, errorText } from '../api.ts';
import { formatSize } from '../attach.ts';
import { useCompanionSettings } from '../companion/CompanionDock.tsx';
import { canDesktop, chatProject, desktopWindow, useDesktopOpen, useHidePanel } from '../companion/desktop.ts';
import { BACKGROUND_LABELS } from '../companion/outfits.ts';
import { useDesk } from '../desk.ts';
import { CompanionInitiative } from './CompanionInitiative.tsx';
import { CompanionTalk } from './CompanionTalk.tsx';
import { CompanionVoice } from './CompanionVoice.tsx';
import { ModelPicker, useModels } from './ModelPicker.tsx';

/** Отправить файл как тело запроса (PUT): модель и движения — бинарные glTF. */
async function upload(url: string, file: File): Promise<CompanionSettings> {
  const res = await fetch(url, { method: 'PUT', body: file, headers: { 'content-type': 'application/octet-stream' } });
  const data = (await res.json().catch(() => null)) as (CompanionSettings & { error?: string }) | null;
  if (!res.ok) throw new Error(data?.error ?? `HTTP ${res.status}`);
  return data as CompanionSettings;
}

/** Подпись наряда или фона. */
function itemLabel(it: CompanionItem, labels: Record<string, string> = {}): string {
  if (it.kind === 'custom') return `Своя: ${it.label ?? 'custom.vrm'}`;
  return labels[it.name] ?? it.name;
}

/** Персонаж: имя, характер, манера речи — сохраняются кнопкой. */
function CharacterForm({ s, busy, onSave }: { s: CompanionSettings; busy: boolean; onSave: (c: CompanionSettings['character']) => void }) {
  const [c, setC] = useState(s.character);
  const saved = s.character;
  useEffect(() => setC(saved), [saved.name, saved.personality, saved.speech]); // eslint-disable-line react-hooks/exhaustive-deps
  const dirty = c.name !== saved.name || c.personality !== saved.personality || c.speech !== saved.speech;
  return (
    <div className="companion-character">
      <label>
        <span>Имя</span>
        <input
          value={c.name}
          maxLength={40}
          placeholder="Например, Мира"
          onChange={(e) => setC({ ...c, name: e.target.value })}
        />
      </label>
      <label>
        <span>Характер</span>
        <textarea
          value={c.personality}
          maxLength={1500}
          placeholder="Какая она: весёлая, дерзкая, заботливая, любит котиков…"
          onChange={(e) => setC({ ...c, personality: e.target.value })}
        />
      </label>
      <label>
        <span>Манера речи</span>
        <textarea
          value={c.speech}
          maxLength={600}
          placeholder="Как говорит: коротко, на ты, с шутками, без смайликов…"
          onChange={(e) => setC({ ...c, speech: e.target.value })}
        />
      </label>
      <div>
        <button
          className="btn small"
          disabled={busy || !dirty}
          onClick={() => onSave(c)}
        >
          Сохранить персонажа
        </button>
      </div>
    </div>
  );
}

/**
 * «Компаньон» (настройки → Вид): 3D-аватар VRM в чате куратора (`companion.rs`). По умолчанию
 * выключен; встроенной модели нет — пока владелец не загрузит свою `.vrm`, переключатель
 * неактивен. Включённый добавляет куратору персонажа и правило про теги (со следующего запуска
 * куратора). Симпатия, наряды, фоны и движения лежат в DATA_DIR и переживают перезапуск.
 */
export function CompanionCard() {
  const live = useCompanionSettings();
  const [local, setLocal] = useState<CompanionSettings | null>(null);
  const s = local ?? live.data;
  const [busy, setBusy] = useState(false);
  const { notify } = useDesk();
  const outfitInput = useRef<HTMLInputElement>(null);
  const bgInput = useRef<HTMLInputElement>(null);
  const motionInput = useRef<HTMLInputElement>(null);
  const post = (body: Record<string, unknown>) => api<CompanionSettings>('/api/companion', { json: body });

  const run = async (what: () => Promise<CompanionSettings>, ok: string) => {
    setBusy(true);
    try {
      setLocal(await what());
      notify(ok, 'ok');
    } catch (e) {
      notify(errorText(e), 'error');
    } finally {
      setBusy(false);
    }
  };

  const addModel = (
    <input
      ref={outfitInput}
      type="file"
      accept=".vrm"
      hidden
      onChange={(e) => {
        const f = e.target.files?.[0];
        e.target.value = '';
        if (f) void run(() => upload(`/api/companion/outfits/${encodeURIComponent(f.name)}`, f), `Модель «${f.name}» добавлена`);
      }}
    />
  );

  if (!s) return <section className="card">{live.error ? <div className="banner">{live.error}</div> : <p className="muted small">Загружаю…</p>}</section>;
  return (
    <section className="card companion-card">
      <div className="card-title">Компаньон</div>
      <p className="muted small">
        3D-девочка в чате куратора: дышит, моргает, следит за курсором, показывает эмоции из ответа куратора и реагирует на доску (агент работает, ждёт вас, задача
        влита, ошибка). По просьбе в чате переодевается, меняет фон и танцует — если симпатии хватает. Модели в S.L.V.S. нет: нужна своя <code>.vrm</code>{' '}
        (например, из VRoid Studio). three.js и модель грузятся, только когда компаньон включён. Персонажа и правило тегов куратор получит после перезапуска.
      </p>
      {!s.hasModel && (
        <div className="banner warn companion-no-model">
          <span>Модели нет — загрузите свою .vrm. Без неё компаньон выключен.</span>
          <button
            className="btn small"
            disabled={busy}
            onClick={() => outfitInput.current?.click()}
          >
            Загрузить .vrm
          </button>
        </div>
      )}
      <label
        className="check"
        title={s.hasModel ? undefined : 'Сначала загрузите свою .vrm'}
      >
        <input
          type="checkbox"
          checked={s.enabled}
          disabled={busy || !s.hasModel}
          onChange={(e) => void run(() => api<CompanionSettings>('/api/companion', { json: { enabled: e.target.checked } }), e.target.checked ? 'Компаньон включён' : 'Компаньон выключен')}
        />{' '}
        Компаньон в чате куратора
      </label>

      <CompanionDesktop disabled={!s.enabled || !s.hasModel} />

      <CompanionChatModel
        value={s.chatModel ?? ''}
        busy={busy}
        onChange={(m) => void run(() => post({ chatModel: m }), m ? `Мини-чат: модель ${m}` : 'Мини-чат: модель — авто')}
      />

      <CompanionVoice />

      <CompanionTalk />

      <CompanionInitiative
        s={s}
        busy={busy}
        onPatch={(initiative, ok) => void run(() => post({ initiative }), ok)}
      />

      <p className="muted small">
        <b>Персонаж.</b> Добавляется к стилю общения куратора, только когда компаньон включён. Имя владельца и важные факты куратор помнит в своих записях — их видно ниже, в «Что я о тебе помню».
      </p>
      <CharacterForm
        s={s}
        busy={busy}
        onSave={(c) => void run(() => post(c), 'Персонаж сохранён')}
      />

      <div className="companion-row">
        <span>
          Симпатия: <b>{s.affection.level}/{s.affection.max}</b> · {s.affection.tierLabel}
          <span className="muted small">
            {' '}
            · растёт от дружелюбия и похвалы, падает от грубости и долгого молчания (за ответ не больше ±{s.affection.step})
          </span>
        </span>
        <button
          className="btn small ghost"
          disabled={busy}
          onClick={() => void run(() => post({ affection: 30 }), 'Симпатия сброшена')}
        >
          Сбросить
        </button>
      </div>
      <p className="muted small">
        Открываются с уровня:{' '}
        {Object.entries(s.motionLevels)
          .filter(([, l]) => l > 0)
          .sort((a, b) => a[1] - b[1])
          .map(([m, l]) => `${m} ${l}${s.affection.level >= l ? ' ✓' : ''}`)
          .join(', ')}
        {s.affection.history.length > 0 && (
          <>
            <br />
            Недавно: {s.affection.history.map((h) => `${h.delta > 0 ? '+' : ''}${h.delta}${h.why === 'decay' ? ' (молчание)' : h.why === 'owner' ? ' (вручную)' : ''}`).join(', ')}
          </>
        )}
      </p>

      <div className="companion-row">
        <span>
          Наряд <span className="muted small">(или «переоденься» в чате)</span>
          {s.outfits.length === 0 && <span className="muted small"> — нарядов нет, загрузите .vrm</span>}
          <span className="companion-chips">
            {s.outfits.map((o) => (
              <span key={o.name}>
                <button
                  className={`chip${o.name === s.outfit ? ' on' : ''}`}
                  disabled={busy}
                  title={o.size ? formatSize(o.size) : undefined}
                  onClick={() => void run(() => post({ outfit: o.name }), `Наряд: ${itemLabel(o)}`)}
                >
                  {itemLabel(o)}
                </button>
                <button
                  className="chip"
                  disabled={busy}
                  title="Удалить наряд"
                  aria-label={`Удалить наряд ${o.name}`}
                  onClick={() =>
                    void run(
                      () => api<CompanionSettings>(o.kind === 'custom' ? '/api/companion/model' : `/api/companion/outfits/${encodeURIComponent(o.name)}`, { method: 'DELETE' }),
                      `Наряд ${o.name} удалён`,
                    )
                  }
                >
                  ×
                </button>
              </span>
            ))}
          </span>
        </span>
        <button
          className="btn small"
          disabled={busy}
          onClick={() => outfitInput.current?.click()}
        >
          Добавить .vrm
        </button>
        {addModel}
      </div>

      <div className="companion-row">
        <span>
          Фон на весь чат
          <span className="companion-chips">
            {s.backgrounds.map((b) => (
              <span key={b.name}>
                <button
                  className={`chip${b.name === s.background ? ' on' : ''}`}
                  disabled={busy}
                  onClick={() => void run(() => post({ background: b.name }), `Фон: ${itemLabel(b, BACKGROUND_LABELS)}`)}
                >
                  {itemLabel(b, BACKGROUND_LABELS)}
                </button>
                {b.kind === 'uploaded' && (
                  <button
                    className="chip"
                    disabled={busy}
                    title="Удалить фон"
                    aria-label={`Удалить фон ${b.name}`}
                    onClick={() => void run(() => api<CompanionSettings>(`/api/companion/backgrounds/${encodeURIComponent(b.name)}`, { method: 'DELETE' }), `Фон ${b.name} удалён`)}
                  >
                    ×
                  </button>
                )}
              </span>
            ))}
          </span>
        </span>
        <button
          className="btn small"
          disabled={busy}
          onClick={() => bgInput.current?.click()}
        >
          Добавить картинку
        </button>
        <input
          ref={bgInput}
          type="file"
          accept="image/png,image/jpeg,image/webp"
          hidden
          onChange={(e) => {
            const f = e.target.files?.[0];
            e.target.value = '';
            if (f) void run(() => upload(`/api/companion/backgrounds/${encodeURIComponent(f.name)}`, f), `Фон «${f.name}» добавлен`);
          }}
        />
      </div>

      <div className="companion-row">
        <span>
          Движения: встроенные <span className="muted small">{s.builtinMotions.join(', ')}</span>
          {s.uploadedMotions.length > 0 && (
            <>
              ; свои:{' '}
              {s.uploadedMotions.map((m) => (
                <button
                  key={m}
                  className="chip"
                  disabled={busy}
                  title="Удалить движение"
                  onClick={() => void run(() => api<CompanionSettings>(`/api/companion/motions/${encodeURIComponent(m)}`, { method: 'DELETE' }), `Движение ${m} удалено`)}
                >
                  {m} ×
                </button>
              ))}
            </>
          )}
        </span>
        <button
          className="btn small"
          disabled={busy}
          onClick={() => motionInput.current?.click()}
        >
          Добавить .vrma
        </button>
        <input
          ref={motionInput}
          type="file"
          accept=".vrma"
          multiple
          hidden
          onChange={(e) => {
            const files = [...(e.target.files ?? [])];
            e.target.value = '';
            if (!files.length) return;
            void run(async () => {
              let last: CompanionSettings | null = null;
              for (const f of files) last = await upload(`/api/companion/motions/${encodeURIComponent(f.name)}`, f);
              return last as CompanionSettings;
            }, files.length === 1 ? `Движение «${files[0].name}» добавлено` : `Движений добавлено: ${files.length}`);
          }}
        />
      </div>
      <p className="muted small">
        Бесплатные движения VRMA от VRoid Project (pixiv Inc.) можно скачать на{' '}
        <a
          href="https://vroid.booth.pm/items/5512385"
          target="_blank"
          rel="noreferrer"
        >
          BOOTH
        </a>{' '}
        (бесплатно, VRMA_MotionPack.zip) и добавить сюда файлы <code>.vrma</code>: VRMA_01…07 станут <code>show_body</code>, <code>greeting</code>,{' '}
        <code>peace</code>, <code>shoot</code>, <code>spin</code>, <code>model_pose</code>, <code>squat</code>, остальные — по имени файла (тег{' '}
        <code>[motion:имя]</code>). В репозиторий S.L.V.S. они не входят: условия VRoid запрещают распространять файлы. Character animation credits to pixiv
        Inc.'s VRoid Project.
      </p>
    </section>
  );
}

/** Компаньон на рабочем столе: отдельное окно приложения (в браузере — только подсказка). */
/** Модель мини-чата в окне на рабочем столе: своя, не куратора; по умолчанию — дешёвая открытая. */
function CompanionChatModel({ value, busy, onChange }: { value: string; busy: boolean; onChange: (model: string) => void }) {
  const models = useModels(chatProject(), true);
  return (
    <div className="companion-row">
      <span className="small">Модель мини-чата</span>
      <ModelPicker
        info={models.data}
        value={value}
        onChange={(m) => {
          if (!busy && m !== value) onChange(m);
        }}
        title="Модель мини-чата на рабочем столе (своя, не куратора)"
        defaultLabel="Авто — дешёвая открытая"
        defaultSub="Qwen, DeepSeek, GLM, Kimi, Llama, gpt-oss…: доступная в CLIProxy, лёгкие первыми"
      />
    </div>
  );
}

function CompanionDesktop({ disabled }: { disabled: boolean }) {
  const [hide, setHide] = useHidePanel();
  const open = useDesktopOpen();
  const { notify } = useDesk();
  if (!canDesktop()) {
    return <p className="muted small">Вынести компаньона на рабочий стол (прозрачное окно поверх других) можно в приложении S.L.V.S.</p>;
  }
  const toggle = () =>
    void desktopWindow(open ? 'close' : 'open').catch((e: unknown) => notify(errorText(e), 'error'));
  return (
    <div className="companion-row companion-desktop">
      <button
        className="btn small"
        disabled={disabled && !open}
        onClick={toggle}
        title="Отдельное прозрачное окно без рамки; оно же — в меню значка S.L.V.S. в трее"
      >
        {open ? 'Вернуть в панель' : 'Вынести на рабочий стол'}
      </button>
      <label className="check">
        <input
          type="checkbox"
          checked={hide}
          onChange={(e) => setHide(e.target.checked)}
        />{' '}
        Прятать в панели, пока компаньон на рабочем столе
      </label>
    </div>
  );
}
