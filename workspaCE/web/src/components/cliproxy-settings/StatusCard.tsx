import { useState } from 'react';
import { api } from '../../api.ts';
import type { KeyState, Status } from './types.ts';
import { Chip, Row, useAction, Msg } from './ui.tsx';

export function StatusCard({ s, onChanged }: { s: Status; onChanged: () => void }) {
  const { busy, msg, run } = useAction(onChanged);
  const managed = s.units.find((u) => u.managed) ?? null;
  const foreign = s.units.filter((u) => !u.managed);
  const service = async (action: string, unit?: string) => (await api<{ message: string }>('/api/cliproxy/admin/service', { json: { action, unit } })).message;
  const install = async () => {
    const r = await api<{ version: string; path: string; checksum: string; restarted: boolean; createdConfig: string | null; notes: string[] }>('/api/cliproxy/admin/install', { method: 'POST' });
    return [`Установлен ${r.version} в ${r.path}`, r.checksum, r.restarted ? 'перезапущен' : '', r.createdConfig ? `создан конфиг ${r.createdConfig}` : '', ...r.notes].filter(Boolean).join(' · ');
  };
  const ver = s.version ?? (s.installed ? 'не определена' : '—');
  return (
    <section className="card">
      <div className="card-title cpx-title">
        <span>CLIProxy</span>
        {!s.installed ? <Chip tone="off">не установлен</Chip> : s.reachable ? <Chip tone="ok">работает</Chip> : <Chip tone="warn">не запущен</Chip>}
      </div>
      <p className="muted small">
        Локальный прокси, через который ходят сессии Claude Code и агенты доски. Релизы —{' '}
        <a
          href={s.upstream}
          target="_blank"
          rel="noreferrer"
        >
          router-for-me/CLIProxyAPI
        </a>{' '}
        (MIT).
      </p>
      <div className="cpx-rows">
        <Row label="Программа">{s.binary ?? <span className="muted">не найдена · ставится в {s.installDir}</span>}</Row>
        <Row label="Версия">
          {ver}
          {s.latest && (
            <span className="muted">
              {' '}
              · последняя {s.latest.version}
              {s.updateAvailable && <Chip tone="warn">есть обновление</Chip>}
            </span>
          )}
          {s.latestError && <span className="muted"> · {s.latestError}</span>}
        </Row>
        <Row label="Конфиг">
          {s.config ? (
            <>
              {s.config}
              {!s.configExists && <span className="muted"> (нет файла)</span>}
              {s.configLayout && <span className="muted"> · {s.configLayout === 'v8' ? 'раскладка v8' : 'старая раскладка'}</span>}
            </>
          ) : (
            <span className="muted">не найден</span>
          )}
          {s.configError && <div className="cpx-err">{s.configError}</div>}
        </Row>
        <Row label="Папка учёток">{s.authDir ?? <span className="muted">—</span>}</Row>
        <Row label="Адрес">
          {s.baseUrl} {s.reachable ? <Chip tone="ok">порт открыт</Chip> : <Chip tone={s.installed ? 'warn' : 'off'}>не отвечает</Chip>}
        </Row>
        <Row label="Процесс">{s.process ? `pid ${s.process.pid}${s.process.supervised ? ' · запущен панелью' : ''}` : <span className="muted">нет</span>}</Row>
        <Row label="Служба">
          {managed ? (
            <>
              {managed.name} · {managed.active ?? '?'} · автозапуск {managed.enabled === 'enabled' ? 'вкл' : 'выкл'}
              {!managed.ours && <span className="muted"> · ваш юнит</span>}
            </>
          ) : s.launchd ? (
            <span className="muted">LaunchAgent создастся при запуске: прокси переживёт закрытие приложения</span>
          ) : !s.systemd ? (
            <span className="muted">systemd пользователя нет — панель запускает процесс сама</span>
          ) : (
            <span className="muted">не настроена</span>
          )}
          {foreign.map((u) => (
            <div
              key={u.name}
              className="cpx-sub"
            >
              Найден юнит <b>{u.name}</b>
              {u.active && ` (${u.active}, ${u.enabled ?? '?'})`}
              {u.path ? ` — ${u.path}` : ''}
              {s.systemd && (
                <button
                  type="button"
                  className="btn small"
                  disabled={busy !== null}
                  onClick={() => void run('adopt', () => service('adopt', u.name))}
                >
                  Использовать его
                </button>
              )}
            </div>
          ))}
        </Row>
      </div>
      <div className="cpx-actions">
        {(!s.installed || s.updateAvailable) && (
          <button
            type="button"
            className="btn primary"
            disabled={busy !== null || !s.latest}
            onClick={() => void run('install', install)}
          >
            {busy === 'install' ? 'Скачиваю…' : s.installed ? `Обновить до ${s.latest?.version}` : 'Установить'}
          </button>
        )}
        {s.installed && !s.reachable && (
          <button
            type="button"
            className="btn"
            disabled={busy !== null}
            onClick={() => void run('start', () => service('start'))}
          >
            Запустить
          </button>
        )}
        {s.installed && s.running && (
          <>
            <button
              type="button"
              className="btn"
              disabled={busy !== null}
              onClick={() => void run('restart', () => service('restart'))}
            >
              Перезапустить
            </button>
            <button
              type="button"
              className="btn"
              disabled={busy !== null}
              onClick={() => {
                if (confirm('Остановить CLIProxy? Сессии Claude и агенты доски встанут, пока он не запущен.')) void run('stop', () => service('stop'));
              }}
            >
              Остановить
            </button>
          </>
        )}
        {s.installed && (s.systemd || s.launchd) && (!managed || managed.enabled !== 'enabled') && foreign.length === 0 && (
          <button
            type="button"
            className="btn"
            disabled={busy !== null}
            onClick={() => void run('enable', () => service('enable'))}
          >
            Включить автозапуск
          </button>
        )}
        {managed?.enabled === 'enabled' && (
          <button
            type="button"
            className="btn"
            disabled={busy !== null}
            onClick={() => void run('disable', () => service('disable'))}
          >
            Выключить автозапуск
          </button>
        )}
        <button
          type="button"
          className="btn"
          disabled={busy !== null}
          onClick={() => void run('check', async () => void (await api('/api/cliproxy/status?fresh=1')))}
        >
          Проверить обновления
        </button>
      </div>
      <Msg msg={msg} />
    </section>
  );
}

// ---------- ключи ----------

export function KeysCard({ s, onChanged }: { s: Status; onChanged: () => void }) {
  const { busy, msg, run } = useAction(onChanged);
  const [values, setValues] = useState<Record<string, string>>({});
  const setKey = (which: string, generate: boolean) =>
    run(which, async () => {
      const r = await api<{ message: string }>('/api/cliproxy/admin/keys', { json: generate ? { which, generate: true } : { which, value: values[which] ?? '' } });
      setValues((v) => ({ ...v, [which]: '' }));
      return r.message;
    });
  const rows: [string, string, KeyState, string][] = [
    ['client', 'Клиентский ключ', s.clientKey, 'CLIPROXY_CLIENT_KEY — им ходят сессии и агенты доски'],
    ['management', 'Ключ управления', s.managementKey, 'CLIPROXY_MANAGEMENT_KEY — лимиты, учётки, журнал'],
  ];
  return (
    <section className="card">
      <div className="card-title">Ключи</div>
      <p className="muted small">
        Хранятся в {s.keysFile} (права 0600) и в конфиге прокси. Здесь не показываются.
      </p>
      {rows.map(([which, label, k, hint]) => {
        const set = k.inFile || k.inEnv;
        const missing = which === 'client' && s.clientKeyInConfig === false;
        return (
          <div
            key={which}
            className="cpx-key"
          >
            <div className="cpx-key-head">
              <b>{label}</b> {set ? <Chip tone={missing ? 'fail' : 'ok'}>{missing ? 'задан, но нет в конфиге' : 'задан'}</Chip> : <Chip tone="off">не задан</Chip>}
              {k.inEnv && <span className="muted small"> · из окружения панели</span>}
              <div className="muted small">{hint}</div>
            </div>
            <div className="cpx-key-edit">
              <input
                type="password"
                autoComplete="new-password"
                placeholder="новый ключ"
                value={values[which] ?? ''}
                onChange={(e) => setValues({ ...values, [which]: e.target.value })}
              />
              <button
                type="button"
                className="btn"
                disabled={busy !== null || !(values[which] ?? '').trim()}
                onClick={() => void setKey(which, false)}
              >
                Задать
              </button>
              <button
                type="button"
                className="btn"
                disabled={busy !== null}
                onClick={() => {
                  if (!set || confirm(`Заменить ${label.toLowerCase()} новым? Старый перестанет работать после перезапуска прокси.`)) void setKey(which, true);
                }}
              >
                Сгенерировать
              </button>
            </div>
          </div>
        );
      })}
      <Msg msg={msg} />
    </section>
  );
}
