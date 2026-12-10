import { useState } from 'react';
import { useApi, useDeskEvents } from '../api.ts';
import { refreshesCliproxy } from '../modelsEvents.ts';
import { t } from '../i18n/index.ts';
import type { Status } from './cliproxy-settings/types.ts';
import { StatusCard, KeysCard } from './cliproxy-settings/StatusCard.tsx';
import { ConfigCard } from './cliproxy-settings/ConfigCard.tsx';
import { AccountsCard } from './cliproxy-settings/AccountsCard.tsx';
import { BothubConnectCard, ProvidersCard } from './cliproxy-settings/ProvidersCard.tsx';
import { ModelsCard, LogsCard, DiagCard } from './cliproxy-settings/ModelsCard.tsx';
import './CliproxySettings.css';

/**
 * Вкладка настроек «CLIProxy»: установка и обновление, служба, конфиг, ключи, учётки, провайдеры
 * с API-ключами, модели, журнал и проверка — и на ПК, и с привязанного телефона. Ключи сюда не
 * приходят — только «задан».
 */

export function CliproxySettings() {
  const [tick, setTick] = useState(0);
  const reload = () => setTick((n) => n + 1);
  // Прокси поднят сторожем или перезапущен из другого места — состояние и списки свежие.
  useDeskEvents((e) => {
    if (refreshesCliproxy(e)) reload();
  });
  const st = useApi<Status>('/api/cliproxy/status', tick);
  const s = st.data;
  if (!s) return <div className="page-loading">{st.error ?? t('integrations.cliproxy.checking')}</div>;
  return (
    <div className="cpx">
      <StatusCard
        s={s}
        onChanged={reload}
      />
      <BothubConnectCard
        tick={tick}
        onChanged={reload}
      />
      {s.installed && (
        <>
          <ConfigCard
            tick={tick}
            onChanged={reload}
          />
          <KeysCard
            s={s}
            onChanged={reload}
          />
          <AccountsCard
            s={s}
            tick={tick}
          />
          <ProvidersCard
            tick={tick}
          />
          <ModelsCard
            tick={tick}
          />
          <LogsCard tick={tick} />
          <DiagCard tick={tick} />
        </>
      )}
    </div>
  );
}
