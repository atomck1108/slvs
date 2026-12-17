import { StrictMode } from 'react';
import { createRoot } from 'react-dom/client';
import { App } from './App.tsx';
import { ext } from './ext.ts';
import './styles.css';
// Тема «Пульт» — после всех стилей: её правила перекрывают базовые при той же специфичности.
import './styles/console.css';
import { installExpandSelection } from './expandSelection.ts';
import { installDropGuard } from './components/Attachments.tsx';
import { installAnimationGate } from './anim.ts';
import { installLinkHandler } from './links.ts';
import { installMotionMode } from './motion.ts';
import { installRevealFx } from './fx.ts';
import { loadLang, setLang } from './i18n/index.ts';
import { subscribeDesk } from './api.ts';

installExpandSelection();
installDropGuard();
installAnimationGate();
// Плавные анимации, если окно рисует через GPU (motion.ts).
installMotionMode();
// Раскрытие аккордеонов и меню «⋯» — содержимое проявляется (fx.ts, только в плавном режиме).
installRevealFx();
// Ссылки в чатах и тексте: внешние — в системном браузере (окно S.L.V.S.) или новой вкладке.
installLinkHandler();

// Отдельное окно сборки (своя страница вместо панели).
const Alt = ext.pageRoot?.() ?? null;

// Язык панели — с сервера до первого кадра (не дольше секунды); дальше — по событию `lang-changed`.
subscribeDesk((e) => {
  if (e.type === 'lang-changed') setLang(e.lang);
});
void Promise.race([loadLang(), new Promise((r) => setTimeout(r, 1000))]).then(() => {
  createRoot(document.getElementById('root')!).render(<StrictMode>{Alt ? <Alt /> : <App />}</StrictMode>);
});

// Service worker нужен для установки на главный экран и push; работает только по HTTPS или на localhost.
if (!Alt && 'serviceWorker' in navigator && window.isSecureContext) {
  navigator.serviceWorker.register('/sw.js', { scope: '/' }).catch(() => {});
}
