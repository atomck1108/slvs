import { StrictMode } from 'react';
import { createRoot } from 'react-dom/client';
import { App } from './App.tsx';
import { DesktopCompanion } from './companion/DesktopCompanion.tsx';
import { isDesktopPage } from './companion/desktop.ts';
import './styles.css';
import { installExpandSelection } from './expandSelection.ts';
import { installDropGuard } from './components/Attachments.tsx';
import { installAnimationGate } from './anim.ts';
import { installLinkHandler } from './links.ts';
import { installMotionMode } from './motion.ts';

installExpandSelection();
installDropGuard();
installAnimationGate();
// Плавные анимации, если окно рисует через GPU (motion.ts).
installMotionMode();
// Ссылки в чатах и тексте: внешние — в системном браузере (окно S.L.V.S.) или новой вкладке.
installLinkHandler();

// Окно компаньона на рабочем столе (`/?companion=desktop`) — только аватар, без панели.
const desktop = isDesktopPage();

createRoot(document.getElementById('root')!).render(<StrictMode>{desktop ? <DesktopCompanion /> : <App />}</StrictMode>);

// Service worker нужен для установки на главный экран и push; работает только по HTTPS или на localhost.
if (!desktop && 'serviceWorker' in navigator && window.isSecureContext) {
  navigator.serviceWorker.register('/sw.js', { scope: '/' }).catch(() => {});
}
