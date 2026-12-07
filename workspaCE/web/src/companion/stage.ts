// Сцена компаньона на three.js + @pixiv/three-vrm (MIT). Грузится лениво вместе с Companion.tsx:
// в основной чанк three.js не попадает. Подходы к покою, морганию, взгляду и эмоциям — по ChatVRM
// (pixiv, MIT) и AIRI (moeru-ai, MIT); код свой.

import * as THREE from 'three';
import { GLTFLoader } from 'three/examples/jsm/loaders/GLTFLoader.js';
import { VRMLoaderPlugin, VRMUtils, type VRM } from '@pixiv/three-vrm';
import { VRMAnimationLoaderPlugin, createVRMAnimationClip, type VRMAnimation } from '@pixiv/three-vrm-animation';

import {
  blendPose,
  blinkWeight,
  doubleBlink,
  DURATION,
  envelope,
  envelopeSec,
  FADE,
  FIDGET_DURATION,
  FIDGETS,
  fidgetPose,
  HOLD,
  idlePose,
  isBuiltin,
  moodPose,
  motionPose,
  nextBlink,
  nextFidget,
  nextSaccade,
  talkPose,
  type Bone,
  type BuiltinMotion,
  type Fidget,
  type Pose,
} from './motions.ts';
import { awayYaw, commandTurn, eyesAway, facingMode, facingStep, glanceTwist, initialFacing, turnSway, type FacingSignals } from './facing.ts';
import { TOUCH_BONES, zoneOf, type BonePoints, type TouchZone } from './touch.ts';
import { EMOTIONS, visemes, type Emotion, type Viseme } from './tags.ts';
import type { SpeakInput } from './bus.ts';
import { mouthOpen, rmsOf } from './voice.ts';
import { typingNow } from '../typing.ts';
import { smoothMotion } from '../motion.ts';

export type Framing = 'corner' | 'full' | 'face';

const VISEMES: Viseme[] = ['aa', 'ih', 'ou', 'ee', 'oh'];
/** Сколько держится эмоция из тега или реакции, с. */
const EMOTION_HOLD = 5;
/**
 * Кадров в секунду. Плавный режим (motion.ts: окно рисует через GPU) — 60, пока печатают — 30.
 * Экономный (каждый кадр — перерисовка всего окна WebKitGTK) — 30, пока печатают — 4: ввод важнее.
 */
const FPS = { smooth: 60, smoothTyping: 30, eco: 30, ecoTyping: 4 };

/** Частота кадров аватара сейчас. */
export function companionFps(smooth: boolean, typing: boolean): number {
  if (smooth) return typing ? FPS.smoothTyping : FPS.smooth;
  return typing ? FPS.ecoTyping : FPS.eco;
}
/** Буква заглушки речи, с. */
const CHAR_TIME = 0.075;
/** Переход от прежней позы к новому движению, с (без рывка, когда движение сменяет движение). */
const CROSSFADE = 0.45;
/** Насколько камера следует за высотой бёдер (села — лицо в кадре): угол и лицо — целиком. */
const FOLLOW: Record<Framing, number> = { corner: 1, face: 1, full: 0.6 };
/**
 * Поглаживание: куда подаётся тело (добавки к углам костей). Голова — к руке; затылок — голову
 * вперёд (подставляет шею); спина — чуть назад, к ладони; поясница — прогиб.
 */
const STROKE_LEAN: Partial<Record<TouchZone, Partial<Record<Bone, [number, number, number]>>>> = {
  head: { head: [0.12, 0, 0.1] },
  face: { head: [0.02, 0, 0.2] },
  nape: { head: [0.16, 0, 0], neck: [0.06, 0, 0] },
  back: { chest: [-0.05, 0, 0], spine: [-0.03, 0, 0], head: [-0.04, 0, 0] },
  lowerBack: { spine: [-0.09, 0, 0], chest: [-0.04, 0, 0], hips: [0.05, 0, 0] },
};
/** Выражения, которые движения ставят сами (сбрасываются, когда движение кончилось). */
const FACE_EXTRA = ['blinkLeft', 'blinkRight'];

type Playing =
  | { kind: 'builtin'; name: BuiltinMotion; start: number; dur: number }
  | { kind: 'vrma'; name: string; action: THREE.AnimationAction; end: number };

export class CompanionStage {
  private renderer: THREE.WebGLRenderer;
  private scene = new THREE.Scene();
  private camera = new THREE.PerspectiveCamera(28, 1, 0.1, 30);
  private last = performance.now();
  /** VRM 0.x: нормализованные кости повёрнуты на 180° вокруг Y — углы x и z зеркалим (как three-vrm-animation). */
  private mirror = false;
  private lookTarget = new THREE.Object3D();
  private vrm: VRM | null = null;
  private mixer: THREE.AnimationMixer | null = null;
  private loader: GLTFLoader;
  private raf = 0;
  private time = 0;
  private framing: Framing;
  private headY = 1.35;
  private hipsY = 0;
  private pointer = { x: 0, y: 0, at: -100 };
  private gaze = { x: 0, y: 0 };
  private blinkAt = 2;
  /** Второе моргание подряд (двойное). */
  private blinkAgain = false;
  /** Саккады: смещение взгляда и когда следующее. */
  private saccade = { x: 0, y: 0, until: 0 };
  /** Мелочи покоя: какая играет и когда следующая. */
  private fidget: { name: Fidget; start: number } | null = null;
  private fidgetAt = 8;
  /** Вес позы эмоции (плавно входит и выходит). */
  private moodW = 0;
  private moodName = 'neutral';
  private talkW = 0;
  /** Поза прошлого кадра и переход от неё (смена движения без рывка). */
  private lastPose: Pose | null = null;
  private fade: { from: Pose; start: number } | null = null;
  private liftCam = 0;
  private camBase = { y: 0, lookY: 0 };
  /** Бёдра модели (сырые) и их высота в покое: камера следует за настоящим опусканием тела. */
  private rawHips: THREE.Object3D | null = null;
  private hipsRestY = 0;
  private tmp = new THREE.Vector3();
  private emotion: { name: Emotion; until: number } = { name: 'neutral', until: 0 };
  private weights = new Map<string, number>();
  private playing: Playing | null = null;
  private busy = false;
  private visible = true;
  private speech: { seq: (Viseme | null)[]; start: number } | null = null;
  private analyser: { node: AnalyserNode; buf: Uint8Array<ArrayBuffer>; ctx: AudioContext; stop: () => void } | null = null;
  /** Громкость звука, который играет голос компаньона (`voice.ts`): рот по ней. */
  private level: (() => number) | null = null;
  /** Последнее открытие рта на холсте (`data-mouth`): видно на стенде и в тестах страницы. */
  private shownMouth = -1;
  /** Касания: луч по модели, поглаживание (голова тянется к руке). */
  private ray = new THREE.Raycaster();
  private boundsAt = -100;
  private stroke: TouchZone | null = null;
  /** Последняя поглаживаемая зона: наклон уходит плавно в ту же сторону. */
  private leanZone: TouchZone | null = null;
  private strokeW = 0;
  private vrmaCache = new Map<string, Promise<VRMAnimation | null>>();
  private observer: IntersectionObserver | null = null;
  /**
   * Поворот всем телом (`facing.ts`): угол корня модели поверх исходного (`baseYaw` — 0 у VRM 1.0,
   * π у VRM 0.x после `rotateVRM0`). Корень, а не бёдра: бёдра крутят spin, sit, мелочи покоя и
   * дорожки VRMA, а `lookAt`, луч касаний и рамка окна считают в мировых координатах.
   */
  private facing = initialFacing();
  private baseYaw = 0;
  /** Курсор над моделью (время) и последняя проверка лучом. */
  private hoverAt = -100;
  private hoverPickAt = -100;
  /** Разовые сигналы «повернуться к хозяину»: ответ пришёл, «занята» началось. */
  private replyPulse = false;
  private nudgePulse = false;
  /** Последнее касание (время): поворот держится, новый не начинается. */
  private touchAt = -100;
  /** Речь и движение поворачивают лицом (реплики и движения касаний — нет). */
  private speechFaces = true;
  private busyPulse = false;
  private reduced = typeof matchMedia === 'function' ? matchMedia('(prefers-reduced-motion: reduce)') : null;
  /** Показанный угол на холсте (`data-facing`, для стенда). */
  private shownFacing = '';
  private onMove = (e: PointerEvent) => {
    const r = this.canvas.getBoundingClientRect();
    if (!r.width) return;
    // Курсор над моделью — оглянуться на хозяина (луч не чаще 5 раз в секунду).
    const inside = e.clientX >= r.left && e.clientX <= r.right && e.clientY >= r.top && e.clientY <= r.bottom;
    if (inside && this.time - this.hoverPickAt >= 0.2) {
      this.hoverPickAt = this.time;
      if (this.hit(e.clientX, e.clientY)) this.hoverAt = this.time;
    }
    const cx = r.left + r.width / 2;
    const cy = r.top + r.height * 0.3;
    const scale = Math.max(window.innerWidth, window.innerHeight) / 2;
    this.pointer = { x: Math.max(-1, Math.min(1, (e.clientX - cx) / scale)), y: Math.max(-1, Math.min(1, (cy - e.clientY) / scale)), at: this.time };
  };

  constructor(
    private canvas: HTMLCanvasElement,
    framing: Framing,
    private motionUrl: (name: string) => string,
  ) {
    this.framing = framing;
    this.renderer = new THREE.WebGLRenderer({ canvas, alpha: true, antialias: true, powerPreference: 'low-power' });
    this.renderer.setPixelRatio(Math.min(window.devicePixelRatio || 1, 1.5));
    this.renderer.outputColorSpace = THREE.SRGBColorSpace;
    const light = new THREE.DirectionalLight(0xffffff, Math.PI);
    light.position.set(1, 1.5, 2).normalize();
    this.scene.add(light, new THREE.AmbientLight(0xffffff, 0.6), this.lookTarget);
    this.loader = new GLTFLoader();
    this.loader.register((parser) => new VRMLoaderPlugin(parser));
    this.loader.register((parser) => new VRMAnimationLoaderPlugin(parser));
    window.addEventListener('pointermove', this.onMove, { passive: true });
    this.observer = new IntersectionObserver((entries) => {
      this.visible = entries.some((e) => e.isIntersecting);
    });
    this.observer.observe(canvas);
    this.resize();
    this.loop();
  }

  /** Модель наряда (загруженная владельцем `.vrm`). */
  async load(url: string): Promise<void> {
    const gltf = await this.loader.loadAsync(url);
    const vrm = gltf.userData.vrm as VRM | undefined;
    if (!vrm) throw new Error('В файле нет VRM');
    VRMUtils.removeUnnecessaryVertices(gltf.scene);
    VRMUtils.combineSkeletons(gltf.scene);
    VRMUtils.rotateVRM0(vrm);
    vrm.scene.traverse((o) => {
      o.frustumCulled = false;
    });
    if (this.vrm) {
      this.scene.remove(this.vrm.scene);
      VRMUtils.deepDispose(this.vrm.scene);
    }
    this.vrm = vrm;
    this.mirror = vrm.meta.metaVersion === '0';
    this.baseYaw = vrm.scene.rotation.y;
    this.facing = initialFacing(this.time);
    this.mixer = new THREE.AnimationMixer(vrm.scene);
    this.playing = null;
    if (vrm.lookAt) vrm.lookAt.target = this.lookTarget;
    this.scene.add(vrm.scene);
    vrm.update(0);
    const head = vrm.humanoid.getRawBoneNode('head');
    const v = new THREE.Vector3();
    if (head) this.headY = head.getWorldPosition(v).y;
    this.hipsY = vrm.humanoid.getNormalizedBoneNode('hips')?.position.y ?? 0;
    this.rawHips = vrm.humanoid.getRawBoneNode('hips');
    this.hipsRestY = this.rawHips ? this.rawHips.getWorldPosition(v).y : 0;
    this.liftCam = 0;
    this.frame(this.framing);
  }

  /** Кадр камеры: угол — по пояс, полный экран — почти в рост, лицо — для свёрнутого аватара. */
  frame(f: Framing) {
    this.framing = f;
    const h = this.headY;
    const c = this.camera;
    if (f === 'face') {
      c.fov = 22;
      c.position.set(0, h + 0.03, 0.75);
      this.camBase = { y: h + 0.03, lookY: h - 0.01 };
    } else if (f === 'corner') {
      c.fov = 26;
      c.position.set(0, h - 0.12, 1.75);
      this.camBase = { y: h - 0.12, lookY: h - 0.2 };
    } else {
      c.fov = 30;
      c.position.set(0, h * 0.78, 2.9);
      this.camBase = { y: h * 0.78, lookY: h * 0.62 };
    }
    this.aimCamera();
    c.updateProjectionMatrix();
  }

  /** Камера по базе кадра и сдвигу за бёдрами (села — опускается за лицом). */
  private aimCamera() {
    const dy = this.liftCam * FOLLOW[this.framing];
    this.camera.position.y = this.camBase.y + dy;
    this.camera.lookAt(0, this.camBase.lookY + dy, 0);
  }

  resize() {
    const w = this.canvas.clientWidth || 1;
    const h = this.canvas.clientHeight || 1;
    this.renderer.setSize(w, h, false);
    this.camera.aspect = w / h;
    this.camera.updateProjectionMatrix();
  }

  /**
   * Зона модели под точкой экрана (касание): луч по мешам VRM, точка попадания — к ближайшей кости
   * (`touch.ts`). Мимо модели — `null`.
   */
  pick(clientX: number, clientY: number): TouchZone | null {
    const vrm = this.vrm;
    const hit = this.hit(clientX, clientY);
    if (!vrm || !hit) return null;
    const bones: BonePoints = {};
    const v = new THREE.Vector3();
    for (const name of TOUCH_BONES) {
      const node = vrm.humanoid.getRawBoneNode(name as Parameters<typeof vrm.humanoid.getRawBoneNode>[0]);
      if (node) {
        node.getWorldPosition(v);
        bones[name] = [v.x, v.y, v.z];
      }
    }
    return zoneOf([hit.point.x, hit.point.y, hit.point.z], bones);
  }

  /**
   * Стенд: `data-probe='[[x,y],…]'` (client px) — зоны этих точек в `data-probe-zones` (без касаний и
   * реакций; карта зон на живой модели); `data-probe="bones"` — кости на экране в `data-probe-bones`.
   */
  private probe() {
    const raw = this.canvas.dataset.probe;
    if (!raw) return;
    delete this.canvas.dataset.probe;
    if (raw === 'bones') {
      this.canvas.dataset.probeBones = JSON.stringify(this.screenBones());
      return;
    }
    try {
      if (raw.startsWith('{')) {
        // Мировые координаты: точки попадания и кости (замер лица на стенде).
        const { world } = JSON.parse(raw) as { world: [number, number][] };
        const hits = world.map(([x, y]) => this.hit(x, y)?.point.toArray() ?? null);
        const bones: Record<string, number[]> = {};
        const v = new THREE.Vector3();
        for (const name of TOUCH_BONES) {
          const node = this.vrm?.humanoid.getRawBoneNode(name as Parameters<VRM['humanoid']['getRawBoneNode']>[0]);
          if (node) bones[name] = node.getWorldPosition(v).toArray();
        }
        this.canvas.dataset.probeWorld = JSON.stringify({ hits, bones });
        return;
      }
      const pts = JSON.parse(raw) as [number, number][];
      this.canvas.dataset.probeZones = JSON.stringify(pts.map(([x, y]) => this.pick(x, y)));
    } catch {
      this.canvas.dataset.probeZones = '[]';
    }
  }

  /** Стенд: кости на экране (client px) — куда кликать за грудь, губы, поясницу. */
  private screenBones(): Record<string, [number, number]> {
    const vrm = this.vrm;
    const r = this.canvas.getBoundingClientRect();
    const out: Record<string, [number, number]> = {};
    if (!vrm) return out;
    const v = new THREE.Vector3();
    for (const name of TOUCH_BONES) {
      const node = vrm.humanoid.getRawBoneNode(name as Parameters<typeof vrm.humanoid.getRawBoneNode>[0]);
      if (!node) continue;
      node.getWorldPosition(v).project(this.camera);
      out[name] = [r.left + ((v.x + 1) / 2) * r.width, r.top + ((1 - v.y) / 2) * r.height];
    }
    return out;
  }

  /** Попадание луча из точки экрана в видимый меш модели (мировые координаты — с поворотом тела). */
  private hit(clientX: number, clientY: number): THREE.Intersection | null {
    const vrm = this.vrm;
    const r = this.canvas.getBoundingClientRect();
    if (!vrm || !r.width || !r.height) return null;
    this.refreshBounds(vrm);
    this.ray.setFromCamera(new THREE.Vector2(((clientX - r.left) / r.width) * 2 - 1, -((clientY - r.top) / r.height) * 2 + 1), this.camera);
    return this.ray.intersectObject(vrm.scene, true).find((h) => h.object.visible && (h.object as THREE.Mesh).isMesh) ?? null;
  }

  /** Границы скинов — по текущей позе (без них луч и рамка — поза загрузки), не чаще раза в секунду. */
  private refreshBounds(vrm: VRM) {
    if (this.time - this.boundsAt <= 1) return;
    this.boundsAt = this.time;
    vrm.scene.traverse((o) => {
      if (o instanceof THREE.SkinnedMesh) {
        o.computeBoundingSphere();
        o.computeBoundingBox();
      }
    });
  }

  /**
   * Рамка модели на экране (client px) по текущей позе; без модели — `null`. Окно компаньона на
   * рабочем столе пропускает клики мимо неё к окнам под ним.
   */
  screenBox(): { x: number; y: number; w: number; h: number } | null {
    const vrm = this.vrm;
    const r = this.canvas.getBoundingClientRect();
    if (!vrm || !r.width || !r.height) return null;
    this.refreshBounds(vrm);
    const box = new THREE.Box3().setFromObject(vrm.scene);
    if (box.isEmpty()) return null;
    let [x0, y0, x1, y1] = [Infinity, Infinity, -Infinity, -Infinity];
    const v = new THREE.Vector3();
    for (let i = 0; i < 8; i++) {
      v.set(i & 1 ? box.max.x : box.min.x, i & 2 ? box.max.y : box.min.y, i & 4 ? box.max.z : box.min.z).project(this.camera);
      const px = r.left + ((v.x + 1) / 2) * r.width;
      const py = r.top + ((1 - v.y) / 2) * r.height;
      [x0, y0, x1, y1] = [Math.min(x0, px), Math.min(y0, py), Math.max(x1, px), Math.max(y1, py)];
    }
    x0 = Math.max(r.left, x0);
    y0 = Math.max(r.top, y0);
    x1 = Math.min(r.right, x1);
    y1 = Math.min(r.bottom, y1);
    return x1 > x0 && y1 > y0 ? { x: x0, y: y0, w: x1 - x0, h: y1 - y0 } : null;
  }

  /** Гладят (зона) или перестали: голова подаётся навстречу руке. */
  setStroking(zone: TouchZone | null) {
    this.stroke = zone;
    if (zone) this.leanZone = zone;
  }

  setBusy(busy: boolean) {
    if (busy && !this.busy) this.busyPulse = true;
    this.busy = busy;
  }

  /** Повернуться лицом к хозяину (пришёл ответ куратора или мини-чата, реплика, реакция). */
  attend(newReply = true) {
    if (newReply) this.replyPulse = true;
    else this.nudgePulse = true;
  }

  /**
   * Повернуться по команде (тег `[turn:…]`): угол в радианах (`turnAngle`), держит `COMMAND_HOLD` с.
   * Речь этого же ответа и «повернуться к хозяину» от него угол не сбивают.
   */
  turnTo(yaw: number) {
    this.replyPulse = false;
    this.nudgePulse = false;
    this.facing = commandTurn(this.facing, this.time, yaw);
  }

  /** Коснулись (клик): тело не разворачивается, поворот держится. */
  touched() {
    this.touchAt = this.time;
  }

  emote(name: Emotion, hold = EMOTION_HOLD) {
    this.emotion = { name, until: name === 'neutral' ? 0 : this.time + hold };
  }

  /**
   * Движение: загруженное `.vrma` или встроенное; неизвестное — молча мимо. Своё `.vrma` с тем же
   * именем (`peace`, `spin` из пакета VRoid) важнее процедурного.
   */
  async play(name: string, uploaded: readonly string[]) {
    if (isBuiltin(name) && !(uploaded.includes(name) && this.vrm && this.mixer)) {
      this.stopVrma();
      if (this.lastPose) this.fade = { from: this.lastPose, start: this.time };
      this.fidget = null;
      this.playing = { kind: 'builtin', name, start: this.time, dur: DURATION[name] };
      return;
    }
    if (!uploaded.includes(name) || !this.vrm || !this.mixer) return;
    let p = this.vrmaCache.get(name);
    if (!p) {
      p = this.loader
        .loadAsync(this.motionUrl(name))
        .then((g) => ((g.userData.vrmAnimations as VRMAnimation[] | undefined) ?? [])[0] ?? null)
        .catch(() => null);
      this.vrmaCache.set(name, p);
    }
    const anim = await p;
    if (!anim || !this.vrm || !this.mixer) return;
    this.stopVrma();
    const clip = createVRMAnimationClip(anim, this.vrm);
    const action = this.mixer.clipAction(clip);
    action.reset().setLoop(THREE.LoopOnce, 1).fadeIn(0.3).play();
    action.clampWhenFinished = true;
    this.playing = { kind: 'vrma', name, action, end: this.time + Math.min(clip.duration, 12) };
  }

  private stopVrma() {
    if (this.playing?.kind === 'vrma') this.playing.action.stop();
    this.mixer?.stopAllAction();
  }

  /** Говорить; `face` — повернуться лицом к хозяину (ответ на касание — нет). */
  speak(input: SpeakInput, face = true) {
    this.stopSpeaking();
    this.speechFaces = face;
    if ('text' in input) {
      this.speech = { seq: visemes(input.text), start: this.time };
      return;
    }
    if ('level' in input) {
      this.level = input.level;
      return;
    }
    // Готовый звук (точка расширения): сцена играет его сама и открывает рот по громкости.
    try {
      const ctx = new AudioContext();
      const node = ctx.createAnalyser();
      node.fftSize = 512;
      let stop = () => {};
      const a = input.audio;
      if (a instanceof HTMLMediaElement) {
        const src = ctx.createMediaElementSource(a);
        src.connect(node);
        node.connect(ctx.destination);
        void a.play();
        stop = () => a.pause();
      } else if (a instanceof MediaStream) {
        ctx.createMediaStreamSource(a).connect(node);
      } else {
        const src = ctx.createBufferSource();
        src.buffer = a;
        src.connect(node);
        node.connect(ctx.destination);
        src.start();
        src.onended = () => this.stopSpeaking();
        stop = () => src.stop();
      }
      this.analyser = { node, buf: new Uint8Array(new ArrayBuffer(node.fftSize)), ctx, stop };
    } catch {
      this.analyser = null;
    }
  }

  stopSpeaking() {
    this.speech = null;
    this.level = null;
    if (this.analyser) {
      try {
        this.analyser.stop();
      } catch {
        // уже остановлен
      }
      void this.analyser.ctx.close();
      this.analyser = null;
    }
  }

  dispose() {
    cancelAnimationFrame(this.raf);
    window.removeEventListener('pointermove', this.onMove);
    this.observer?.disconnect();
    this.stopSpeaking();
    if (this.vrm) VRMUtils.deepDispose(this.vrm.scene);
    this.renderer.dispose();
  }

  private pending = 0;

  private loop = () => {
    this.raf = requestAnimationFrame(this.loop);
    const now = performance.now();
    this.pending += (now - this.last) / 1000;
    this.last = now;
    if (!this.visible || document.hidden) {
      this.pending = 0;
      return;
    }
    // Запас 10 %: кадры requestAnimationFrame на 60 Гц приходят через 16–17 мс, и строгое «≥ 1/60 с»
    // пропускало бы каждый второй.
    if (this.pending < 0.9 / companionFps(smoothMotion(), typingNow())) return;
    const dt = Math.min(this.pending, 0.25);
    this.pending = 0;
    this.time += dt;
    if (this.canvas.width !== Math.round(this.canvas.clientWidth * this.renderer.getPixelRatio())) this.resize();
    if (this.vrm) this.update(this.vrm, dt);
    this.renderer.render(this.scene, this.camera);
    this.probe();
  };

  private update(vrm: VRM, dt: number) {
    const t = this.time;
    // Поза: покой (или «занята») → тело по эмоции → мелочь покоя или жесты речи → движение.
    let pose: Pose = idlePose(t, this.busy);
    const mood = this.emotion.name;
    if (mood !== this.moodName && this.moodW < 0.02) this.moodName = mood;
    this.moodW += ((mood === this.moodName && mood !== 'neutral' ? 1 : 0) - this.moodW) * (1 - Math.exp(-dt * 3));
    const mp = this.moodW > 0.01 ? moodPose(this.moodName, t) : null;
    if (mp) pose = blendPose(pose, mp, this.moodW);

    const pl = this.playing;
    const speaking = !!this.speech || !!this.analyser || !!this.level;
    // Стенд: `data-pose="kneel:0.5[:90]"` на холсте держит встроенную позу на доле 0…1 с полным весом
    // (снимки поз без ожидания и огибающей); третье — доворот модели, градусы (вид сбоку).
    const [stillName, stillAt, stillYaw] = (this.canvas.dataset.pose ?? '').split(':');
    const still = isBuiltin(stillName) ? stillName : null;
    if (!pl && !still && !this.busy && !speaking && t >= this.fidgetAt && !this.fidget) {
      this.fidget = { name: FIDGETS[Math.floor(Math.random() * FIDGETS.length)], start: t };
    }
    if (this.fidget) {
      const p = (t - this.fidget.start) / FIDGET_DURATION[this.fidget.name];
      if (p >= 1 || pl || still) {
        this.fidget = null;
        this.fidgetAt = t + nextFidget(Math.random());
      } else pose = blendPose(pose, fidgetPose(this.fidget.name, p), envelope(p, 0.25));
    }
    this.talkW += ((speaking && !pl ? 0.7 : 0) - this.talkW) * (1 - Math.exp(-dt * 4));
    if (this.talkW > 0.01) pose = blendPose(pose, talkPose(t), this.talkW);

    if (still) {
      pose = blendPose(pose, motionPose(still, Math.min(0.999, Math.max(0, Number(stillAt) || 0.5)), t), 1);
      pose.yaw = (pose.yaw ?? 0) + ((Number(stillYaw) || 0) * Math.PI) / 180;
    } else if (pl?.kind === 'builtin') {
      const elapsed = t - pl.start;
      const p = elapsed / pl.dur;
      if (p >= 1) this.playing = null;
      else {
        const w = HOLD.has(pl.name) || pl.dur > 8 ? envelopeSec(elapsed, pl.dur, FADE[pl.name]) : envelope(p);
        pose = blendPose(pose, motionPose(pl.name, p, t), w);
      }
    }
    if (this.fade) {
      const k = (t - this.fade.start) / CROSSFADE;
      if (k >= 1) this.fade = null;
      else pose = blendPose(this.fade.from, pose, k * k * (3 - 2 * k));
    }
    // Копия до добавок ниже (взгляд, поворот спиной): переход от неё не добавит их второй раз.
    this.lastPose = { ...pose, bones: { ...pose.bones } };

    // Голова немного поворачивается за взглядом.
    const idleLook = t - this.pointer.at > 4;
    if (t >= this.saccade.until) {
      const n = nextSaccade(Math.random(), Math.random(), Math.random());
      // Взгляд в сторону — только когда курсор не двигается.
      this.saccade = n.away && !idleLook ? { x: 0, y: 0, until: t + 0.6 } : { x: n.x, y: n.y, until: t + n.hold };
    }
    const k = 1 - Math.exp(-dt * 4);
    const gx = (idleLook ? 0 : this.pointer.x) + this.saccade.x;
    const gy = (idleLook ? 0 : this.pointer.y) + this.saccade.y;
    // Саккада — быстрый скачок глаз, голова догоняет плавно (ниже, через gaze).
    this.gaze.x += (gx - this.gaze.x) * k;
    this.gaze.y += (gy - this.gaze.y) * k;
    const head = pose.bones.head ?? [0, 0, 0];
    pose.bones.head = [head[0] - this.gaze.y * 0.12, head[1] + this.gaze.x * 0.25, head[2]];
    // Гладят — тело подаётся к руке (голова, щека, затылок, спина, поясница).
    const sw = this.stroke && STROKE_LEAN[this.stroke] ? 1 : 0;
    this.strokeW += (sw - this.strokeW) * (1 - Math.exp(-dt * 5));
    const lean = this.leanZone ? STROKE_LEAN[this.leanZone] : undefined;
    if (this.strokeW > 0.01 && lean) {
      for (const [bone, d] of Object.entries(lean) as [Bone, [number, number, number]][]) {
        const e = pose.bones[bone] ?? [0, 0, 0];
        pose.bones[bone] = [e[0] + d[0] * this.strokeW, e[1] + d[1] * this.strokeW, e[2] + d[2] * this.strokeW];
      }
    }

    // Поворот всем телом: в покое — куда захочется, к хозяину — при взаимодействии.
    const f = this.turn(t, dt, { hover: t - this.hoverAt < 1, touch: !!this.stroke || t - this.touchAt < 2, speaking: speaking && this.speechFaces, motion: !!pl || !!still });
    // Поза спиной (`away`): бёдра доворачивают тело до 180° от хозяина от текущего угла; через плечо
    // смотрит сама поза, оглядывание сцены молчит.
    const away = Math.min(1, Math.max(0, pose.away ?? 0));
    const twist = glanceTwist(f.yaw, f.glance * (1 - away));
    for (const b of ['spine', 'chest', 'neck', 'head'] as const) {
      if (!twist[b]) continue;
      const e = pose.bones[b] ?? [0, 0, 0];
      pose.bones[b] = [e[0], e[1] + twist[b], e[2]];
    }
    const sway = turnSway(f.vel);
    if (sway) {
      const e = pose.bones.hips ?? [0, 0, 0];
      pose.bones.hips = [e[0], e[1], e[2] + sway];
    }
    // Доворот спиной (`away`) и вполоборота (`yaw`) — всей моделью, а не бёдрами: наклоны бёдер в позе
    // (Эйлер XYZ, наклон снаружи) остаются вперёд по телу, а не по сцене. Угол тела `f.yaw` не меняется.
    const turnAway = away * awayYaw(f.yaw) + (pose.yaw ?? 0);
    vrm.scene.rotation.y = this.baseYaw + f.yaw + turnAway;

    vrm.humanoid.resetNormalizedPose();
    for (const [bone, e] of Object.entries(pose.bones) as [Bone, [number, number, number]][]) {
      const m = this.mirror ? -1 : 1;
      vrm.humanoid.getNormalizedBoneNode(bone)?.rotation.set(m * e[0], e[1], m * e[2]);
    }
    const hips = vrm.humanoid.getNormalizedBoneNode('hips');
    const sink = Math.min(0.95, Math.max(0, pose.sink ?? 0));
    const lift = (pose.lift ?? 0) - sink * this.hipsY;
    if (hips) hips.position.y = this.hipsY + lift;
    // Камера следует за опусканием (села, присела, легла) — по настоящей высоте бёдер модели (масштаб
    // у моделей разный); прыжки не дёргают кадр.
    const drop = this.rawHips ? this.rawHips.getWorldPosition(this.tmp).y - this.hipsRestY : lift;
    const want = lift < -0.02 ? Math.min(0, drop) : 0;
    if (Math.abs(want - this.liftCam) > 1e-4) {
      this.liftCam += (want - this.liftCam) * (1 - Math.exp(-dt * 3));
      this.aimCamera();
    }
    if (pl?.kind === 'vrma') {
      if (t >= pl.end) {
        pl.action.fadeOut(0.3);
        this.playing = null;
      }
      this.mixer?.update(dt);
    } else if (this.mixer && this.mixer.time > 0) {
      this.mixer.update(dt);
    }

    // Взгляд: на курсор, без движения мыши — в камеру.
    const cam = this.camera.position;
    this.lookTarget.position.set(cam.x + (this.gaze.x + this.saccade.x * 0.6) * 1.2, cam.y + (this.gaze.y + this.saccade.y * 0.6) * 0.8, cam.z);
    // Отвернулась (и не оглядывается) — глаза смотрят вперёд по лицу, а не закатываются к хозяину.
    // Угол лица — тело плюс повороты корпуса и головы в позе (через плечо, кружение, оглядывание).
    let faceYaw = f.yaw + turnAway;
    for (const b of ['hips', 'spine', 'chest', 'neck', 'head'] as const) faceYaw += pose.bones[b]?.[1] ?? 0;
    faceYaw = Math.atan2(Math.sin(faceYaw), Math.cos(faceYaw));
    // В позе спиной глаза косят на хозяина через плечо, пока достают.
    const eyesOff = eyesAway(faceYaw) * (1 - away);
    if (eyesOff > 0) {
      const d = Math.hypot(cam.x, cam.z) || 1;
      const ahead = this.tmp.set(Math.sin(faceYaw) * d, this.lookTarget.position.y, Math.cos(faceYaw) * d);
      this.lookTarget.position.lerp(ahead, eyesOff);
    }

    this.updateFace(vrm, dt, pose.face);
    vrm.update(dt);
  }

  /**
   * Шаг поворота (`facing.ts`) с разовыми сигналами. Стенд: `data-face="45"` на холсте держит угол
   * (градусы) без взаимодействий; `data-facing` — угол, оглядывание, режим и секунды до выбора.
   */
  private turn(t: number, dt: number, sig: FacingSignals) {
    const forced = this.canvas.dataset.face;
    const mode = facingMode(smoothMotion(), !!this.reduced?.matches);
    if (forced !== undefined && forced !== '' && Number.isFinite(Number(forced))) {
      this.facing = { ...this.facing, target: (Number(forced) * Math.PI) / 180, nextAt: t + 60, glance: 0, glanceUntil: 0, glanceAt: t + 60 };
      this.facing = facingStep(this.facing, t, dt, {}, 'full');
      this.facing.glanceAt = t + 60;
    } else {
      this.facing = facingStep(this.facing, t, dt, { ...sig, reply: this.replyPulse, nudge: this.nudgePulse, busyStart: this.busyPulse }, mode);
    }
    this.replyPulse = false;
    this.nudgePulse = false;
    this.busyPulse = false;
    // Угол°:оглядывание:режим:с до следующего выбора.
    const f = this.facing;
    const shown = `${Math.round((f.yaw * 180) / Math.PI)}:${f.glance.toFixed(1)}:${mode}:${Math.max(0, Math.ceil(f.nextAt - t))}`;
    if (shown !== this.shownFacing) {
      this.shownFacing = shown;
      this.canvas.dataset.facing = shown;
    }
    return this.facing;
  }

  private updateFace(vrm: VRM, dt: number, face?: Record<string, number>) {
    const em = vrm.expressionManager;
    if (!em) return;
    const t = this.time;
    if (this.emotion.name !== 'neutral' && t > this.emotion.until) this.emotion = { name: 'neutral', until: 0 };
    const target = new Map<string, number>();
    const mood = this.emotion.name;
    if (mood !== 'neutral') {
      if (em.getExpression(mood)) target.set(mood, mood === 'happy' || mood === 'relaxed' ? 0.85 : 1);
      // VRM 0.x без «surprised»: округлённый рот и широко открытые глаза.
      else if (mood === 'surprised') target.set('oh', 0.5);
    }
    if (this.busy && mood === 'neutral' && em.getExpression('relaxed')) target.set('relaxed', 0.25);

    // Рот: по громкости звука (голос) или по буквам текста (звука нет).
    let mouth: Viseme | null = null;
    let open = 0;
    if (this.level) {
      open = mouthOpen(this.level());
      mouth = 'aa';
    } else if (this.speech) {
      const i = Math.floor((t - this.speech.start) / CHAR_TIME);
      if (i >= this.speech.seq.length) this.speech = null;
      else {
        mouth = this.speech.seq[i];
        open = mouth ? 0.75 : 0;
      }
    } else if (this.analyser) {
      this.analyser.node.getByteTimeDomainData(this.analyser.buf);
      open = mouthOpen(rmsOf(this.analyser.buf));
      mouth = 'aa';
    }
    const shown = Math.round(open * 20) / 20;
    if (shown !== this.shownMouth) {
      this.shownMouth = shown;
      this.canvas.dataset.mouth = shown.toFixed(2);
    }
    if (mouth) target.set(mouth, Math.max(target.get(mouth) ?? 0, open));
    // Лицо от движения (поцелуй — «ou», зевок — «aa», сон — глаза закрыты).
    for (const [name, w] of Object.entries(face ?? {})) {
      if (name !== 'blink' && !FACE_EXTRA.includes(name)) target.set(name, Math.max(target.get(name) ?? 0, w));
    }

    // Моргание (не при улыбке «глазами»: у VRoid happy закрывает глаза сама); иногда двойное.
    if (t > this.blinkAt + 0.2) {
      const again = !this.blinkAgain && doubleBlink(Math.random());
      this.blinkAgain = again;
      this.blinkAt = t + (again ? 0.22 : nextBlink(Math.random()));
    }
    const eyesBusy = mood === 'happy' || mood === 'relaxed' || mood === 'sad';
    const blink = Math.max(eyesBusy ? 0 : blinkWeight(t - this.blinkAt), face?.blink ?? 0);

    const k = 1 - Math.exp(-dt * 10);
    for (const name of [...EMOTIONS.filter((e) => e !== 'neutral'), ...VISEMES]) {
      const cur = this.weights.get(name) ?? 0;
      const next = cur + ((target.get(name) ?? 0) - cur) * (VISEMES.includes(name as Viseme) ? Math.min(1, k * 2.5) : k);
      this.weights.set(name, next);
      if (em.getExpression(name)) em.setValue(name, next);
    }
    if (em.getExpression('blink')) em.setValue('blink', blink);
    // Подмигивание: отдельный глаз, если у модели есть такие выражения.
    for (const name of FACE_EXTRA) if (em.getExpression(name)) em.setValue(name, face?.[name] ?? 0);
  }
}
