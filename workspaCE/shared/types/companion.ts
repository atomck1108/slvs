// Типы API: компаньон куратора: настройки, память, голос, распознавание речи. Все импортируются через shared/types.ts.

/** `GET /api/companion`: компаньон куратора (3D-аватар VRM в чате куратора). */
export interface CompanionSettings {
  /** Действует: включён в настройках и есть модель (без модели всегда `false`). */
  enabled: boolean;
  /** Владелец загрузил модель (`custom.vrm` или наряд): встроенной нет, без модели компаньон выключен. */
  hasModel: boolean;
  customModel: { name: string; size: number } | null;
  emotions: string[];
  builtinMotions: string[];
  uploadedMotions: string[];
  /** Персонаж: имя, характер, манера речи (в промпт куратора, только когда компаньон включён). */
  character: { name: string; personality: string; speech: string };
  /** Симпатия к владельцу 0–100: растёт и падает по тегу `[affection:±N]` ответа куратора. */
  affection: {
    level: number;
    max: number;
    step: number;
    tier: string;
    tierLabel: string;
    history: { at: string; delta: number; level: number; why: 'tag' | 'decay' | 'owner' }[];
  };
  /** С какого уровня симпатии открыто движение (нет в списке — с нуля). */
  motionLevels: Record<string, number>;
  tiers: { from: number; key: string; label: string }[];
  /** Действующий наряд (`null` — моделей нет) и все наряды: своя (`custom`) и загруженные. */
  outfit: string | null;
  outfits: CompanionItem[];
  /** Фон полноэкранного режима. */
  background: string;
  backgrounds: CompanionItem[];
  /** Голос: движок, голос, скорость (вкл/выкл и громкость — на устройстве, по умолчанию выключен). */
  voice?: { engine: 'piper' | 'openai' | 'browser'; voice: string; rate: number };
  /** Разговор голосом: движок распознавания (вкл/выкл — на устройстве, по умолчанию выключен). */
  stt?: { engine: 'whisper' | 'openai' | 'browser'; model: string };
  /** Модель мини-чата в окне на рабочем столе; '' — авто: дешёвая открытая из CLIProxy. */
  chatModel?: string;
  /**
   * Инициатива: сама заговаривает (тишина, время суток, доска, возвращение). Интервалы в минутах,
   * `live` — живые реплики дешёвой моделью (`POST /api/companion/line`), ночь — часы `nightFrom`–`nightTo`.
   */
  initiative?: {
    enabled: boolean;
    live: boolean;
    gapMinutes: number;
    silenceMinutes: number;
    workMinutes: number;
    awayMinutes: number;
    quietNight: boolean;
    nightFrom: number;
    nightTo: number;
  };
}

/**
 * `GET /api/companion/memory`: факты о хозяине по проектам — раздел «О хозяине» записок куратора
 * (`companion/owner.rs`). `date` — ближайшая дата события из текста (`YYYY-MM-DD`) или `null`.
 */
export interface OwnerMemory {
  projects: { id: string; name: string; facts: { text: string; date: string | null }[] }[];
  total: number;
  maxFact: number;
  maxFacts: number;
}

/** `GET /api/companion/stt`: движок распознавания речи и состояние движков (ключей здесь нет). */
export interface CompanionSttStatus {
  engine: 'whisper' | 'openai' | 'browser';
  model: string;
  engines: {
    whisper: {
      ready: boolean;
      installed: boolean;
      models: string[];
      model: string | null;
      defaultModel: string;
      downloadable: { name: string; mb: number }[];
      message: string;
    };
    openai: { ready: boolean; host: string; model: string; message: string };
    browser: { ready: boolean; message: string };
  };
  install: { running: boolean; stage: string; error: string | null; done: string | null };
  /** Архив whisper.cpp под эту систему (`null` — macOS: brew install whisper-cpp). */
  installTarget: string | null;
}

/** `GET /api/companion/voice`: настройки голоса и состояние движков (ключей здесь нет). */
export interface CompanionVoiceStatus {
  engine: 'piper' | 'openai' | 'browser';
  voice: string;
  rate: number;
  engines: {
    piper: { ready: boolean; installed: boolean; voices: string[]; defaultVoice: string; message: string };
    openai: { ready: boolean; voices: string[]; defaultVoice: string; host: string; model: string; message: string };
    browser: { ready: boolean; voices: string[]; message: string };
  };
  install: { running: boolean; stage: string; error: string | null; done: string | null };
  /** Архив Piper под эту систему (`null` — macOS: piper-tts в venv). */
  installTarget: string | null;
}

export interface CompanionItem {
  name: string;
  /** `builtin` — только у фонов: встроенных нарядов нет. */
  kind: 'builtin' | 'custom' | 'uploaded';
  size?: number;
  /** Подпись своей модели (имя файла). */
  label?: string;
}
