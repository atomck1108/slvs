// Связь основного чанка с ленивым модулем аватара: чат и доска шлют сюда реплики, сцена (если
// загружена) слушает. Без three.js. Рот по звуку — `companion.speak({ level })`.

import type { Reaction } from './reactions.ts';

/**
 * Что говорит аватар: текст (рот по буквам), готовый звук (сцена играет его сама) или громкость уже
 * играющего звука (`level` — RMS 0…1, голос компаньона: `voice.ts`).
 */
export type SpeakInput = { text: string } | { audio: HTMLAudioElement | AudioBuffer | MediaStream } | { level: () => number };

export type CompanionCommand =
  | { type: 'cue'; cue: Reaction }
  | { type: 'busy'; busy: boolean }
  | { type: 'speak'; input: SpeakInput }
  | { type: 'stop-speaking' }
  /** Голос компаньона зазвучал или стих (микрофон разговора себя не слушает). */
  | { type: 'talking'; talking: boolean };

type Listener = (cmd: CompanionCommand) => void;
const listeners = new Set<Listener>();
let busy = false;
let talking = false;

function send(cmd: CompanionCommand) {
  for (const l of [...listeners]) l(cmd);
}

/** API компаньона для остальной панели (и будущего голоса). */
export const companion = {
  /** Эмоция и/или движение (теги ответа, реакции доски). */
  cue(cue: Reaction) {
    send({ type: 'cue', cue });
  },
  /** «Занята»: агенты доски работают. */
  setBusy(next: boolean) {
    busy = next;
    send({ type: 'busy', busy: next });
  },
  get busy() {
    return busy;
  },
  /**
   * Говорить: рот VRM двигается по визем (aa/ih/ou/ee/oh) — по буквам текста или по громкости
   * звука. Реплики `[say]` озвучивает голос компаньона (`voice.ts`), если владелец его включил.
   */
  speak(input: SpeakInput) {
    send({ type: 'speak', input });
  },
  stopSpeaking() {
    send({ type: 'stop-speaking' });
  },
  /** Голос компаньона звучит (ставит очередь реплик `Companion.tsx`). */
  setTalking(next: boolean) {
    if (talking === next) return;
    talking = next;
    send({ type: 'talking', talking: next });
  },
  get talking() {
    return talking;
  },
  subscribe(l: Listener): () => void {
    listeners.add(l);
    return () => listeners.delete(l);
  },
};
