// «Разговор голосом» компаньона (настройки → Вид → Компаньон): вкл/выкл — на этом устройстве (по
// умолчанию выключен), движок распознавания и модель whisper — на сервере (`companion/stt.rs`).
import { useEffect, useState } from 'react';

import type { CompanionSttStatus } from '../../../shared/types.ts';
import { api, errorText, useApi, useDeskEvents } from '../api.ts';
import { micErrorText, NO_WEB_SPEECH, speechRecognition, STT_ENGINE_LABELS, type SttEngine } from '../companion/talk.ts';
import { useTalkPrefs } from '../companion/useTalkPrefs.ts';

const ENGINES: SttEngine[] = ['whisper', 'openai', 'browser'];

function useSttStatus() {
  const [tick, setTick] = useState(0);
  useDeskEvents((e) => {
    if (e.type === 'companion-changed') setTick((t) => t + 1);
  });
  return useApi<CompanionSttStatus>('/api/companion/stt', tick);
}

/** Что мешает микрофону на этой странице (`''` — ничего). */
function micProblem(): string {
  const md = typeof navigator !== 'undefined' ? navigator.mediaDevices : undefined;
  if (md?.getUserMedia) return '';
  return micErrorText(null, { secure: globalThis.isSecureContext !== false, hasMediaDevices: false });
}

export function CompanionTalk() {
  const live = useSttStatus();
  const [local, setLocal] = useState<CompanionSttStatus | null>(null);
  const st = local ?? live.data;
  useEffect(() => setLocal(null), [live.data]);
  const [prefs, setPrefs] = useTalkPrefs();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const [model, setModel] = useState('');
  const installing = st?.install.running ?? false;
  useEffect(() => {
    if (!installing) return;
    const t = setInterval(() => void live.reload(true), 1500);
    return () => clearInterval(t);
  }, [installing]); // eslint-disable-line react-hooks/exhaustive-deps

  if (!st) return <p className="muted small">{live.error ? `Разговор голосом: ${live.error}` : 'Разговор голосом: загружаю…'}</p>;

  const save = async (body: { engine?: SttEngine; model?: string }) => {
    setBusy(true);
    setError('');
    try {
      setLocal(await api<CompanionSttStatus>('/api/companion/stt', { json: body }));
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(false);
    }
  };
  const install = async () => {
    setError('');
    try {
      setLocal(await api<CompanionSttStatus>('/api/companion/stt/install', { json: { model: model || st.engines.whisper.defaultModel } }));
    } catch (e) {
      setError(errorText(e));
    }
  };

  const w = st.engines.whisper;
  const webSpeech = Boolean(speechRecognition());
  const engineNote = st.engine === 'browser' ? (webSpeech ? '' : NO_WEB_SPEECH) : st.engines[st.engine].message;
  const mic = micProblem();
  return (
    <div className="companion-voice companion-talk">
      <p className="muted small">
        <b>Разговор голосом.</b> Кнопка микрофона в поле ввода куратора: держите и говорите — фраза уходит куратору обычным сообщением, ответ звучит голосом
        компаньона (включите и «Голос» выше). Короткое нажатие — «без рук»: конец фразы по паузе. Пока компаньон говорит, микрофон его не слушает; перебить —
        кнопкой или голосом. Запись не хранится: на сервере она лежит во временном файле только на время распознавания.
      </p>
      <label className="check">
        <input
          type="checkbox"
          checked={prefs.enabled}
          onChange={(e) => setPrefs({ ...prefs, enabled: e.target.checked })}
        />{' '}
        Разговор голосом на этом устройстве
      </label>
      {prefs.enabled && mic && <div className="banner warn small">{mic}</div>}
      <div className="companion-voice-grid">
        <label>
          <span>Распознавание</span>
          <select
            value={st.engine}
            disabled={busy}
            onChange={(e) => void save({ engine: e.target.value as SttEngine })}
          >
            {ENGINES.map((e) => (
              <option
                key={e}
                value={e}
              >
                {STT_ENGINE_LABELS[e]}
                {(e === 'browser' ? webSpeech : st.engines[e].ready) ? '' : ' — не настроен'}
              </option>
            ))}
          </select>
        </label>
        {st.engine === 'whisper' && (
          <label>
            <span>Модель whisper</span>
            <select
              value={st.model}
              disabled={busy}
              onChange={(e) => void save({ model: e.target.value })}
            >
              <option value="">Лучшая из скачанных{w.model ? ` (${w.model})` : ''}</option>
              {w.models.map((m) => (
                <option
                  key={m}
                  value={m}
                >
                  {m}
                </option>
              ))}
            </select>
          </label>
        )}
      </div>
      {engineNote && <div className="banner warn small">{engineNote}</div>}
      {st.engine === 'openai' && st.engines.openai.ready && (
        <p className="muted small">
          Сервис: {st.engines.openai.host}, модель {st.engines.openai.model}. Ключ — <code>SLVS_STT_API_KEY</code> (или <code>SLVS_TTS_API_KEY</code>) в окружении или
          keys.env, в панель он не попадает.
        </p>
      )}
      {st.install.error && <div className="banner warn small">Распознавание не скачалось: {st.install.error}</div>}
      {st.install.done && !installing && st.engine === 'whisper' && <p className="muted small">{st.install.done}</p>}
      {error && <div className="banner warn small">{error}</div>}
      {st.engine === 'whisper' && (st.installTarget || w.installed) && (
        <div className="companion-row">
          <select
            value={model}
            disabled={installing}
            onChange={(e) => setModel(e.target.value)}
            aria-label="Модель для скачивания"
          >
            {w.downloadable.map((d) => (
              <option
                key={d.name}
                value={d.name}
              >
                {d.name} (≈{d.mb} МБ){d.name === w.defaultModel ? ' — по умолчанию' : ''}
              </option>
            ))}
          </select>
          <button
            className="btn small ghost"
            disabled={installing}
            onClick={() => void install()}
            title="whisper.cpp (если его нет) и модель — в папку данных S.L.V.S."
          >
            {installing ? `Скачиваю: ${st.install.stage}…` : 'Скачать распознавание'}
          </button>
        </div>
      )}
    </div>
  );
}
