// Типы API: ворота качества перед слиянием. Все импортируются через shared/types.ts.

export interface QualityCheckResult {
  name: string;
  command: string;
  ok: boolean;
  skipped: boolean;
  secs: number;
  exit: number | null;
  timedOut: boolean;
  tail: string;
  /** Упала только на известных красных тестах (`knownRed`) — считается прошедшей. */
  knownRed?: string[];
}

export interface QualityReviewResult {
  ok: boolean;
  severity: string;
  problems: string[];
  model: string | null;
  note: string | null;
}

export interface QualityRun {
  at: string;
  /** ok | conflict | fail | running | owner (ждёт владельца: защищённые пути) */
  status: string;
  presync: string | null;
  checks: QualityCheckResult[];
  review: QualityReviewResult | null;
  reasons: string[];
}

export interface TaskQuality {
  id: string;
  acceptance: string;
  returns: number;
  retryModel: string | null;
  quality: QualityRun | null;
}

/** Настройки `quality` проекта (страница «Настройки проекта»). */
export interface QualityCheckSetting {
  name: string;
  command: string;
  timeout?: number;
  onlyIf?: string;
  /** Только для задач этого репозитория. */
  repo?: string;
}

export interface QualitySettings {
  checks?: QualityCheckSetting[];
  presync?: boolean;
  independentReview?: { mode?: 'off' | 'big' | 'always'; bigLines?: number; sensitive?: string[]; model?: string; maxTokens?: number; timeout?: number };
  retryOtherModelAfter?: number;
  maxReturns?: number;
  retryModels?: string[];
  /** Перезапусков упавшей проверки на том же коммите (по умолчанию 1, 0 — нет). */
  flakyRetries?: number;
  /** Тесты, красные на базе: на репозиторий (`*` — для всех) или массив для всех. */
  knownRed?: Record<string, string[]> | string[];
}

export interface QualitySuggestion {
  name: string;
  command: string;
  timeout: number;
  onlyIf?: string;
  why: string;
}
