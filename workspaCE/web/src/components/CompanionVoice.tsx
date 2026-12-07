// «Голос» компаньона (настройки → Вид → Компаньон): вкл/выкл и громкость — на этом устройстве
// (по умолчанию выключен), движок, голос и скорость — на сервере (`companion/voice.rs`).
// «Проверить голос» — явная проба, звучит и при выключенном голосе.
import { useEffect, useRef, useState } from 'react';

import type { CompanionVoiceStatus } from '../../../shared/types.ts';
import { api, errorText, useApi, useDeskEvents } from '../api.ts';
import { useVoicePrefs } from '../companion/useVoicePrefs.ts';
import { browserVoices, ENGINE_LABELS, VoicePlayer, type VoiceConfig, type VoiceEngine } from '../companion/voice.ts';

const SAMPLE = 'Привет! Я твой компаньон. Так звучит мой голос.';
const ENGINES: VoiceEngine[] = ['piper', 'openai', 'browser'];

function useVoiceStatus() {
  const [tick, setTick] = useState(0);
  useDeskEvents((e) => {
    if (e.type === 'companion-changed') setTick((t) => t + 1);
  });
  return useApi<CompanionVoiceStatus>('/api/companion/voice', tick);
}

export function CompanionVoice() {
  const live = useVoiceStatus();
  const [local, setLocal] = useState<CompanionVoiceStatus | null>(null);
  const st = local ?? live.data;
  useEffect(() => setLocal(null), [live.data]);
  const [prefs, setPrefs] = useVoicePrefs();
  const [busy, setBusy] = useState(false);
  const [test, setTest] = useState<{ state: 'idle' | 'playing' | 'ok' | 'error'; text: string }>({ state: 'idle', text: '' });
  const player = useRef<VoicePlayer | null>(null);
  const abort = useRef<AbortController | null>(null);
  const [rate, setRate] = useState<number | null>(null);
  const [, setBrowserTick] = useState(0);

  useEffect(
    () => () => {
      abort.current?.abort();
      player.current?.dispose();
    },
    [],
  );
  // Голоса Web Speech приходят не сразу (Chrome грузит их после первого обращения).
  useEffect(() => {
    if (st?.engine !== 'browser' || typeof speechSynthesis === 'undefined') return;
    const on = () => setBrowserTick((t) => t + 1);
    speechSynthesis.addEventListener('voiceschanged', on);
    return () => speechSynthesis.removeEventListener('voiceschanged', on);
  }, [st?.engine]);
  // Пока Piper скачивается — ход раз в 1,5 с.
  const installing = st?.install.running ?? false;
  useEffect(() => {
    if (!installing) return;
    const t = setInterval(() => void live.reload(true), 1500);
    return () => clearInterval(t);
  }, [installing]); // eslint-disable-line react-hooks/exhaustive-deps

  if (!st) return <p className="muted small">{live.error ? `Голос: ${live.error}` : 'Голос: загружаю…'}</p>;

  const save = async (body: Partial<VoiceConfig>) => {
    setBusy(true);
    try {
      setLocal(await api<CompanionVoiceStatus>('/api/companion/voice', { json: body }));
    } catch (e) {
      setTest({ state: 'error', text: errorText(e) });
    } finally {
      setBusy(false);
    }
  };
  const install = async () => {
    try {
      setLocal(await api<CompanionVoiceStatus>('/api/companion/voice/install', { json: {} }));
    } catch (e) {
      setTest({ state: 'error', text: errorText(e) });
    }
  };
  const cfg: VoiceConfig = { engine: st.engine, voice: st.voice, rate: rate ?? st.rate };
  const check = async () => {
    abort.current?.abort();
    const a = new AbortController();
    abort.current = a;
    player.current ??= new VoicePlayer();
    setTest({ state: 'playing', text: 'Синтезирую…' });
    const t0 = performance.now();
    try {
      await player.current.say(SAMPLE, cfg, prefs.volume, a.signal, (p) =>
        setTest({ state: 'playing', text: `Звучит${p.duration ? ` (${p.duration.toFixed(1)} с)` : ''}, рот — ${p.level ? 'по громкости звука' : 'по буквам'}…` }),
      );
      if (!a.signal.aborted) setTest({ state: 'ok', text: `Голос работает: синтез и звук за ${((performance.now() - t0) / 1000).toFixed(1)} с` });
    } catch (e) {
      if (!a.signal.aborted) setTest({ state: 'error', text: errorText(e) });
    }
  };

  const eng = st.engines[st.engine];
  const voices = st.engine === 'browser' ? browserVoices() : eng.voices;
  const defaultVoice = st.engine === 'piper' ? st.engines.piper.defaultVoice : st.engine === 'openai' ? st.engines.openai.defaultVoice : 'русский женский, если есть';
  return (
    <div className="companion-voice">
      <p className="muted small">
        <b>Голос.</b> Реплики <code>[say: …]</code> куратора звучат вслух, рот аватара двигается по громкости звука. Включается на каждом устройстве отдельно; пока
        выключен — ни звука, ни запросов к движку, рот двигается по буквам.
      </p>
      <label className="check">
        <input
          type="checkbox"
          checked={prefs.enabled}
          onChange={(e) => setPrefs({ ...prefs, enabled: e.target.checked })}
        />{' '}
        Голос на этом устройстве
      </label>
      <div className="companion-voice-grid">
        <label>
          <span>Движок</span>
          <select
            value={st.engine}
            disabled={busy}
            onChange={(e) => void save({ engine: e.target.value as VoiceEngine })}
          >
            {ENGINES.map((e) => (
              <option
                key={e}
                value={e}
              >
                {ENGINE_LABELS[e]}
                {st.engines[e].ready ? '' : ' — не настроен'}
              </option>
            ))}
          </select>
        </label>
        <label>
          <span>Голос</span>
          <select
            value={st.voice}
            disabled={busy}
            onChange={(e) => void save({ voice: e.target.value })}
          >
            <option value="">По умолчанию ({defaultVoice})</option>
            {voices.map((v) => (
              <option
                key={v}
                value={v}
              >
                {v}
              </option>
            ))}
          </select>
        </label>
        <label>
          <span>Громкость: {Math.round(prefs.volume * 100)}%</span>
          <input
            type="range"
            min={0}
            max={100}
            step={5}
            value={Math.round(prefs.volume * 100)}
            onChange={(e) => setPrefs({ ...prefs, volume: Number(e.target.value) / 100 })}
          />
        </label>
        <label>
          <span>Скорость: {(rate ?? st.rate).toFixed(1)}×</span>
          <input
            type="range"
            min={0.5}
            max={2}
            step={0.1}
            value={rate ?? st.rate}
            disabled={busy}
            onChange={(e) => setRate(Number(e.target.value))}
            onPointerUp={() => rate !== null && void save({ rate }).then(() => setRate(null))}
            onKeyUp={() => rate !== null && void save({ rate }).then(() => setRate(null))}
          />
        </label>
      </div>
      {eng.message && <div className="banner warn small">{eng.message}</div>}
      {st.engine === 'openai' && st.engines.openai.ready && (
        <p className="muted small">
          Сервис: {st.engines.openai.host}, модель {st.engines.openai.model}. Ключ — <code>SLVS_TTS_API_KEY</code> в окружении или keys.env, в панель он не попадает.
        </p>
      )}
      {st.install.error && <div className="banner warn small">Голос не скачался: {st.install.error}</div>}
      {st.install.done && !installing && st.engine === 'piper' && <p className="muted small">{st.install.done}</p>}
      <div className="companion-row">
        <button
          className="btn small"
          disabled={test.state === 'playing' || installing}
          onClick={() => void check()}
        >
          Проверить голос
        </button>
        {test.state === 'playing' && (
          <button
            className="btn small ghost"
            onClick={() => abort.current?.abort()}
          >
            Стоп
          </button>
        )}
        {st.engine === 'piper' && (
          <button
            className="btn small ghost"
            disabled={installing}
            onClick={() => void install()}
            title="Piper и женский русский голос ru_RU-irina-medium (≈90 МБ) — в папку данных S.L.V.S."
          >
            {installing ? `Скачиваю: ${st.install.stage}…` : st.engines.piper.ready ? 'Скачать голос заново' : 'Скачать голос'}
          </button>
        )}
        {test.text && (
          <span
            className={`small${test.state === 'error' ? ' error-text' : ' muted'}`}
            role="status"
          >
            {test.state === 'error' ? `Голос: ${test.text}. Компаньон работает без звука.` : test.text}
          </span>
        )}
      </div>
    </div>
  );
}
