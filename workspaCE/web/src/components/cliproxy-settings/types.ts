interface UnitInfo {
  name: string;
  path: string | null;
  ours: boolean;
  managed: boolean;
  active: string | null;
  enabled: string | null;
}
export interface KeyState {
  inFile: boolean;
  inEnv: boolean;
}
export interface Status {
  binary: string | null;
  version: string | null;
  loginFlags: string[];
  config: string | null;
  configExists: boolean;
  configError: string | null;
  configLayout: string | null;
  authDir: string | null;
  host: string;
  port: number;
  baseUrl: string;
  reachable: boolean;
  systemd: boolean;
  /** macOS: прокси держит launchd (LaunchAgent). */
  launchd?: boolean;
  units: UnitInfo[];
  process: { pid: number; exe: string | null; supervised: boolean } | null;
  keysFile: string;
  clientKey: KeyState;
  managementKey: KeyState;
  clientKeyInConfig: boolean | null;
  installDir: string;
  installed: boolean;
  running: boolean;
  latest: { version: string; url: string; asset: string | null; checksums: boolean } | null;
  latestError: string | null;
  updateAvailable: boolean;
  upstream: string;
}
export interface Account {
  name: string;
  provider: string;
  label: string;
  status: string;
  message: string | null;
  disabled: boolean;
  unavailable: boolean;
  /** `oauth` — файл учётки, `key` — ключ API из конфига. */
  kind?: 'oauth' | 'key';
  /** Свой прокси (пароль — `***`) или `direct`; `null` — общий из конфигурации. */
  proxyUrl?: string | null;
  proxyHost?: string | null;
}
export interface Provider {
  name: string;
  baseUrl: string;
  prefix: string | null;
  disabled: boolean;
  keys: number;
  models: { name: string; alias?: string; image?: boolean }[];
}
export interface Quiet {
  connected: boolean;
  reason?: string;
  error?: string;
}
export interface Check {
  id: string;
  label: string;
  state: 'ok' | 'warn' | 'fail' | 'off';
  detail: string;
}
export interface LoginView {
  id: string;
  flag: string;
  url: string | null;
  code: string | null;
  prompt: string | null;
  done: boolean;
  ok: boolean;
  error: string | null;
  lines: string[];
}
export interface ModelTest {
  model: string;
  ok: boolean;
  ms: number;
  status: number | null;
  reply: string | null;
  error: string | null;
}

export type Tone = 'ok' | 'warn' | 'fail' | 'off';
