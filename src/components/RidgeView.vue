<script setup lang="ts">
// 山脊主题（D）首页右侧的「夜色山脊线」：深色底上发光细线画出的立体山，线上有流动的光，可以丝滑切到平面（等高线）视图。
// 视觉和交互照用户认可的样稿 桂林山水-效果图/ridge2.html（ridge 模式）。数据 → 山的映射、摆放、高度场都在 ../ridge/model.ts。
// - 悬停：小卡片（名字、大小、档位 / 已选），那座山变亮；单击可清的山 = 发 toggle（HomePage 调 toggleGroup，二次确认照旧）；拖动不算单击（4 像素）。
// - 右上角「立体 / 平面」开关，或按住往上拖视角压平：1.4 秒缓动，横线淡出、等高线淡入。
// - 数据变了（扫描完 / 清理完 / 换盘）：重建地形并从平地升起；只有勾选变了：只更新亮绿，不重建。
// - 暂停渲染：paused（确认弹层 / 二次确认开着）或页面不可见（最小化、document.hidden）；卸载时释放 WebGL 资源。
// - WebGL 建不起来：发 fail（HomePage 退回容量柱）。
import { computed, nextTick, onBeforeUnmount, onMounted, ref, shallowRef, watch } from "vue";
import * as THREE from "three";
import { OrbitControls } from "three/examples/jsm/controls/OrbitControls.js";
import { gbNum } from "../capacity";
import { useMedia } from "../layout";
import {
  clearFrac,
  heightAt,
  isClear,
  layoutRidge,
  layoutSig,
  leftColWidth,
  marchRay,
  peakAt,
  placeLabels,
  waterAt,
  type LabelBox,
  type MountainInput,
  type Peak,
  type Rect,
  type RidgeLayout,
} from "../ridge/model";
import { RIDGE_FRAGMENT, RIDGE_VERTEX } from "../ridge/shader";
import { glBroken, ridgeMemo } from "../ridge/state";

const props = defineProps<{
  /** 山的列表（扫描中为空：只有一片平的横线和流动的光） */
  mountains: MountainInput[];
  freeBytes: number;
  /** 已勾选的组：key → 算进去的字节（selBytes） */
  sel: Record<string, number>;
  /** 暂停渲染（确认弹层 / 二次确认开着） */
  paused: boolean;
  /** 窄窗口 / 竖屏：山脊线在左栏下面，不再叠在左栏底下 */
  narrow: boolean;
}>();
const emit = defineEmits<{ toggle: [key: string]; fail: [] }>();

const TIER = { keep: "别动", review: "要你判断", safe: "可放心清" } as const;
const DOT = { safe: "#d6f24a", review: "#ff8a73", keep: "#7c8780" } as const;
const BG = 0x12171a;
/** 样稿的镜头：相对目标点的偏移 (-44, 210, 256) */
const CAM_OFF = new THREE.Vector3(-44, 210, 256);
/** 立体视角 = 样稿开场镜头的俯角（约 0.89 弧度） */
const PHI_3D = Math.acos(CAM_OFF.y / CAM_OFF.length());
const PHI_FLAT = 0.001;
const R_FLAT = 430;

const reduced = useMedia("(prefers-reduced-motion: reduce)");

const wrap = ref<HTMLDivElement | null>(null);
const cv = ref<HTMLCanvasElement | null>(null);
const lakeEl = ref<HTMLDivElement | null>(null);
const modeEl = ref<HTMLButtonElement | null>(null);
const labEls = new Map<string, HTMLDivElement>();
const setLab = (key: string) => (el: unknown) => {
  if (el) labEls.set(key, el as HTMLDivElement);
  else labEls.delete(key);
};

/** 当前地形（模板用来画标签） */
const layout = shallowRef<RidgeLayout>(layoutRidge([], 0));
const maxBytes = computed(() => layout.value.peaks[0]?.bytes ?? 1);
const flatOn = ref(ridgeMemo.flat);
const knobX = ref(ridgeMemo.flat ? 58 : 0);
const labOpacity = ref(1);
const fading = ref(false);
const hov = shallowRef<Peak | null>(null);
const cardStyle = ref<Record<string, string>>({});
const selOf = (p: Peak) => props.sel[p.key] ?? 0;

// ───── three.js ─────
let renderer: THREE.WebGLRenderer | null = null;
let scene: THREE.Scene | null = null;
let camera: THREE.PerspectiveCamera | null = null;
let controls: OrbitControls | null = null;
let geo: THREE.PlaneGeometry | null = null;
let mat: THREE.ShaderMaterial | null = null;
let mesh: THREE.Mesh | null = null;
let L: RidgeLayout = layout.value;
let curSig = "\u0000";
let whoIdx = new Int16Array(0);
let bestA = new Float32Array(0);
let clearA = new Float32Array(0);
/** 取景结果：立体 / 平面各一份（目标点 + 距离） */
const fit3 = { T: new THREE.Vector3(-34, 5, 6), dist: CAM_OFF.length() };
const fitF = { T: new THREE.Vector3(-34, 5, 6), dist: R_FLAT };
let T0 = 0;
let GROW = 1;
let FLAT = ridgeMemo.flat ? 1 : 0;
let tween: { t0: number; dur: number; phi0: number; phi1: number; r0: number; r1: number; T0: THREE.Vector3; T1: THREE.Vector3 } | null = null;
let raf = 0;
let running = false;
const Tstart = performance.now();
const sph = new THREE.Spherical();
const ndc = new THREE.Vector2();
const ray = new THREE.Raycaster();
let mdirty = false;
let mx = 0;
let my = 0;
let downAt: [number, number] | null = null;
let ro: ResizeObserver | null = null;
let labSizes = new Map<string, { w: number; h: number }>();
let lakeSize = { w: 0, h: 0 };
const tmpV = new THREE.Vector3();

function fail() {
  glBroken.value = true;
  emit("fail");
}

/**
 * 取景：镜头方向固定是样稿那一个（CAM_OFF），只调目标点和远近，让所有山（含山顶、山脚、湖）落在「左栏右边」那块区域里，
 * 上面给开关和标签留地方。山的多少、大小、窗口形状都不一样，固定镜头会把山裁掉（样稿只为一份数据调过）。
 * 立体、平面各取一次景，结果写进 fit3 / fitF（目标点 + 距离），切换时镜头在两者之间缓动。
 */
function frameScene() {
  const el = wrap.value;
  if (!camera || !el) return;
  const W = Math.max(1, el.clientWidth),
    H = Math.max(1, el.clientHeight);
  const inset = props.narrow ? 0 : leftColWidth(window.innerWidth);
  const dir3 = CAM_OFF.clone().normalize();
  const dirF = new THREE.Vector3().setFromSpherical(new THREE.Spherical(1, PHI_FLAT, Math.atan2(CAM_OFF.x, CAM_OFF.z)));
  if (!L.peaks.length) {
    // 扫描中：一片平的横线，用样稿的镜头
    fit3.T.set(L.center.x - (props.narrow ? 0 : 44), 5, L.center.z);
    fit3.dist = CAM_OFF.length();
    fitF.T.copy(fit3.T);
    fitF.dist = R_FLAT;
    return;
  }
  const mx = Math.max(24, W * 0.03);
  const av = props.narrow ? { l: mx, r: W - mx, t: 64, b: H - 24 } : { l: inset + 24, r: W - Math.max(48, mx), t: 112, b: H - 48 };
  // 山脚看得见的范围比半径大：高度掉到 3 以下（线条才暗下去）的那一圈，再加上山脚的不规则（±16%）和偏心
  const ring = (x: number, z: number, r: number, out: THREE.Vector3[]) => {
    for (let k = 0; k < 12; k++) out.push(new THREE.Vector3(x + Math.cos((k * Math.PI) / 6) * r, 0, z + Math.sin((k * Math.PI) / 6) * r));
  };
  const pts: THREE.Vector3[] = [];
  for (const p of L.peaks) {
    const k = Math.max(1, Math.pow(Math.max(0, p.h / 1.5 - 1), 1 / 4.6) / 1.05) * 1.12;
    const cx = p.x + p.lean[0] * p.r * 0.25,
      cz = p.z + p.lean[1] * p.r * 0.25;
    ring(cx, cz, p.r * k, pts);
    if (p.twin) ring(p.x + p.r * 0.38, p.z - p.r * 0.22, p.r * 0.62 * k, pts);
    pts.push(new THREE.Vector3(cx, p.h + 2, cz));
  }
  if (L.lake) ring(L.lake.x, L.lake.z, L.lake.r * 1.1, pts);
  const f3 = fitView(dir3, CAM_OFF.length(), pts, av, W, H);
  const fF = fitView(dirF, R_FLAT, pts, av, W, H);
  fit3.T.copy(f3.T);
  fit3.dist = f3.dist;
  fitF.T.copy(fF.T);
  fitF.dist = fF.dist;
}

/** 从 dir 方向看，调目标点（贴地 y = 5）和距离，让 pts 投影后落在 av（像素）里、居中 */
function fitView(dir: THREE.Vector3, dist0: number, pts: THREE.Vector3[], av: { l: number; r: number; t: number; b: number }, W: number, H: number) {
  let dist = dist0;
  const T = new THREE.Vector3(L.center.x, 5, L.center.z);
  const cam = camera!.clone();
  cam.aspect = W / H;
  cam.updateProjectionMatrix();
  const right = new THREE.Vector3(),
    up = new THREE.Vector3();
  for (let it = 0; it < 10; it++) {
    cam.position.copy(T).addScaledVector(dir, dist);
    cam.lookAt(T);
    cam.updateMatrixWorld();
    let x0 = Infinity,
      x1 = -Infinity,
      y0 = Infinity,
      y1 = -Infinity;
    for (const q of pts) {
      tmpV.copy(q).project(cam);
      const px = (tmpV.x * 0.5 + 0.5) * W,
        py = (-tmpV.y * 0.5 + 0.5) * H;
      x0 = Math.min(x0, px);
      x1 = Math.max(x1, px);
      y0 = Math.min(y0, py);
      y1 = Math.max(y1, py);
    }
    const s = Math.max((x1 - x0) / (av.r - av.l), (y1 - y0) / (av.b - av.t));
    const wpp = (2 * dist * Math.tan(THREE.MathUtils.degToRad(cam.fov / 2))) / H;
    right.setFromMatrixColumn(cam.matrixWorld, 0);
    up.setFromMatrixColumn(cam.matrixWorld, 1);
    T.addScaledVector(right, ((x0 + x1) / 2 - (av.l + av.r) / 2) * wpp);
    // 屏幕 y 向下：内容偏下 → 镜头往下看（目标点沿 -up 移动）
    T.addScaledVector(up, -((y0 + y1) / 2 - (av.t + av.b) / 2) * wpp);
    T.addScaledVector(dir, (5 - T.y) / dir.y);
    dist *= Math.min(3, Math.max(0.5, s));
  }
  return { T, dist: Math.min(dist0 * 3, Math.max(dist0 * 0.6, dist)) };
}

function setCam(phi: number, radius?: number) {
  if (!camera || !controls) return;
  const off = camera.position.clone().sub(controls.target);
  sph.setFromVector3(off);
  sph.phi = phi;
  if (radius) sph.radius = radius;
  camera.position.copy(controls.target).add(new THREE.Vector3().setFromSpherical(sph));
  camera.lookAt(controls.target);
}

function resetCamera() {
  if (!camera || !controls) return;
  frameScene();
  // 立体：样稿开场的镜头方向；平面：正上方
  const flat = FLAT > 0.5;
  const f = flat ? fitF : fit3;
  controls.target.copy(f.T);
  camera.position.copy(f.T).add(CAM_OFF.clone().setLength(fit3.dist));
  camera.lookAt(f.T);
  if (flat) setCam(PHI_FLAT, f.dist);
  const k = fit3.dist / CAM_OFF.length();
  controls.minDistance = 120 * k;
  controls.maxDistance = Math.max(520 * k, fitF.dist * 1.1);
  controls.update();
}

function initGL(): boolean {
  const canvas = cv.value;
  if (!canvas) return false;
  // 先试一下这台机器能不能建 WebGL（不能就直接退回容量柱，免得 three.js 在控制台报一串错）
  try {
    const probe = document.createElement("canvas");
    const gl = probe.getContext("webgl2") ?? probe.getContext("webgl");
    if (!gl) return false;
    (gl as WebGLRenderingContext).getExtension("WEBGL_lose_context")?.loseContext();
  } catch {
    return false;
  }
  try {
    renderer = new THREE.WebGLRenderer({ canvas, antialias: true, powerPreference: "high-performance" });
  } catch {
    renderer = null;
    return false;
  }
  renderer.setPixelRatio(Math.min(2, window.devicePixelRatio || 1));
  renderer.setClearColor(BG, 1);
  canvas.addEventListener("webglcontextlost", onLost);
  scene = new THREE.Scene();
  scene.background = new THREE.Color(BG);
  camera = new THREE.PerspectiveCamera(30, 1.6, 1, 2000);
  controls = new OrbitControls(camera, canvas);
  controls.enableDamping = true;
  controls.enablePan = false;
  controls.maxPolarAngle = 1.22;
  controls.minPolarAngle = 0;
  // 先摆好镜头（第一帧就要算视角）：上次是平面就还是平面
  camera.position.copy(CAM_OFF);
  camera.lookAt(controls.target);
  if (ridgeMemo.flat) setCam(PHI_FLAT, R_FLAT);
  controls.update();
  mat = new THREE.ShaderMaterial({
    uniforms: {
      uFlatF: { value: FLAT },
      uFlat: { value: FLAT },
      uTime: { value: 0 },
      uGrow: { value: 1 },
      uHov: { value: new THREE.Vector3(0, 0, 0) },
      uHovA: { value: 0 },
      uFlow: { value: reduced.value ? 0 : 1 },
      uLake: { value: new THREE.Vector2(58, 42) },
      uCenter: { value: new THREE.Vector2(10, 6) },
      uFade: { value: new THREE.Vector2(95, 150) },
    },
    vertexShader: RIDGE_VERTEX,
    fragmentShader: RIDGE_FRAGMENT,
  });
  mesh = new THREE.Mesh(new THREE.BufferGeometry(), mat);
  scene.add(mesh);
  return true;
}

function onLost(e: Event) {
  e.preventDefault();
  stop();
  fail();
}

/** 按当前地形建网格（样稿：320 × 250、360 段；淡出范围更大时网格跟着放大） */
function build(next: RidgeLayout, rise: boolean) {
  L = next;
  layout.value = next;
  if (!mesh || !mat) return;
  const half = Math.max(160, next.fade[1] + 6);
  const W = Math.max(320, half * 2);
  const D = Math.max(250, half * 1.6);
  const segX = Math.min(460, Math.round((360 * W) / 320));
  const segZ = Math.round((segX * D) / W);
  const g = new THREE.PlaneGeometry(W, D, segX, segZ);
  g.rotateX(-Math.PI / 2);
  g.translate(next.center.x, 0, next.center.z);
  const pos = g.attributes.position as THREE.BufferAttribute;
  const n = pos.count;
  whoIdx = new Int16Array(n);
  bestA = new Float32Array(n);
  clearA = new Float32Array(n);
  const watA = new Float32Array(n);
  const pcA = new Float32Array(n * 2);
  for (let i = 0; i < n; i++) {
    const x = pos.getX(i),
      z = pos.getZ(i);
    const { H, who, best } = heightAt(next, x, z);
    pos.setY(i, H);
    whoIdx[i] = who;
    bestA[i] = best;
    const p = who >= 0 ? next.peaks[who] : null;
    pcA[i * 2] = p ? p.x : next.center.x;
    pcA[i * 2 + 1] = p ? p.z : next.center.z;
    watA[i] = waterAt(next, x, z);
  }
  g.setAttribute("clr", new THREE.BufferAttribute(clearA, 1));
  g.setAttribute("wat", new THREE.BufferAttribute(watA, 1));
  g.setAttribute("pc", new THREE.BufferAttribute(pcA, 2));
  g.computeVertexNormals();
  const old = geo;
  geo = g;
  mesh.geometry = g;
  old?.dispose();
  recomputeClr();
  const u = mat.uniforms;
  if (next.lake) u.uLake.value.set(next.lake.x, next.lake.z);
  u.uCenter.value.set(next.center.x, next.center.z);
  u.uFade.value.set(next.fade[0], next.fade[1]);
  // 不升起：把起点放到 1.5 秒前，渲染循环算出来就是 1
  T0 = performance.now() - (rise ? 0 : 1600);
  GROW = rise ? 0 : 1;
  hov.value = null;
  resetCamera();
  void nextTick(measureLabels);
}

/** 亮绿：勾选的山，从山顶往下削掉 selBytes / bytes 那么高的一截（样稿的 recomputeClr），不重建地形 */
function recomputeClr() {
  if (!geo) return;
  const frac = L.peaks.map((p) => clearFrac(props.sel[p.key] ?? 0, p.bytes));
  for (let i = 0; i < whoIdx.length; i++) {
    const w = whoIdx[i];
    clearA[i] = w >= 0 && isClear(L.peaks[w], bestA[i], frac[w]) ? 1 : 0;
  }
  (geo.attributes.clr as THREE.BufferAttribute).needsUpdate = true;
}

// ───── 标签 ─────
function measureLabels() {
  labSizes = new Map();
  for (const [k, el] of labEls) labSizes.set(k, { w: el.offsetWidth, h: el.offsetHeight });
  if (lakeEl.value) lakeSize = { w: lakeEl.value.offsetWidth, h: lakeEl.value.offsetHeight };
}

function project(x: number, y: number, z: number, W: number, H: number): [number, number] {
  tmpV.set(x, y, z).project(camera!);
  return [(tmpV.x * 0.5 + 0.5) * W, (-tmpV.y * 0.5 + 0.5) * H];
}

function placeAll(W: number, H: number) {
  if (!camera) return;
  const s = (1 - FLAT * 0.985) * GROW;
  const inset = props.narrow ? 0 : leftColWidth(window.innerWidth);
  const top = props.narrow ? 8 : 52;
  const bounds: Rect = { x: inset + 8, y: top, w: W - inset - 16, h: H - top - 8 };
  const taken: Rect[] = [];
  const mode = modeEl.value;
  if (mode) taken.push({ x: mode.offsetLeft, y: mode.offsetTop, w: mode.offsetWidth, h: mode.offsetHeight });
  // 湖心的字：永远显示（在画面里时），先占位
  if (L.lake && lakeEl.value) {
    const [x, y] = project(L.lake.x, -4 * (1 - FLAT), L.lake.z + 4, W, H);
    const r = { x: x - lakeSize.w / 2, y: y - lakeSize.h, w: lakeSize.w, h: lakeSize.h };
    const ok = r.x >= bounds.x && r.x + r.w <= bounds.x + bounds.w && r.y >= 0 && r.y + r.h <= H;
    lakeEl.value.style.visibility = ok ? "visible" : "hidden";
    lakeEl.value.style.transform = `translate(${Math.round(r.x)}px, ${Math.round(r.y)}px)`;
    if (ok) taken.push(r);
  }
  const boxes: LabelBox[] = [];
  for (const p of L.peaks) {
    const sz = labSizes.get(p.key);
    if (!sz) continue;
    const [ax, ay] = project(p.x + p.lean[0] * p.r * 0.25, (p.h + 2) * s, p.z + p.lean[1] * p.r * 0.25, W, H);
    boxes.push({ id: p.key, ax, ay, w: sz.w, h: sz.h });
  }
  const max = props.narrow ? (FLAT > 0.5 ? 6 : 4) : FLAT > 0.5 ? 10 : 6;
  const shown = placeLabels(boxes, bounds, max, taken);
  for (const b of boxes) {
    const el = labEls.get(b.id);
    if (!el) continue;
    const on = shown.has(b.id);
    el.style.visibility = on ? "visible" : "hidden";
    if (on) el.style.transform = `translate(${Math.round(b.ax - b.w / 2)}px, ${Math.round(b.ay - b.h)}px)`;
  }
}

// ───── 悬停 / 点选 ─────
function pick(): Peak | null {
  if (!camera || !L.peaks.length) return null;
  ray.setFromCamera(ndc, camera);
  const s = Math.max(0.001, (1 - FLAT * 0.985) * GROW);
  const hit = marchRay(L, ray.ray.origin, ray.ray.direction, s);
  if (!hit) return null;
  const i = peakAt(L, hit.x, hit.z);
  return i >= 0 ? L.peaks[i] : null;
}

function showCard() {
  const p = hov.value;
  const el = wrap.value;
  if (!p || !el) return;
  const W = el.clientWidth;
  // 卡片在鼠标右上方；靠右边时放到鼠标左边，不出画面
  const st: Record<string, string> = { top: `${Math.max(8, my - 74)}px` };
  if (mx + 18 + 260 > W) st.right = `${Math.max(8, W - mx + 18)}px`;
  else st.left = `${mx + 18}px`;
  cardStyle.value = st;
}

function onMove(e: PointerEvent) {
  const r = cv.value!.getBoundingClientRect();
  mx = e.clientX - r.left;
  my = e.clientY - r.top;
  ndc.set((mx / r.width) * 2 - 1, -(my / r.height) * 2 + 1);
  mdirty = true;
  if (!running) tick();
}
function onLeave() {
  hov.value = null;
  mdirty = false;
}
function onDown(e: PointerEvent) {
  downAt = [e.clientX, e.clientY];
}
function onUp(e: PointerEvent) {
  if (!downAt || Math.hypot(e.clientX - downAt[0], e.clientY - downAt[1]) > 4) {
    downAt = null;
    return;
  }
  downAt = null;
  const r = cv.value!.getBoundingClientRect();
  ndc.set(((e.clientX - r.left) / r.width) * 2 - 1, -((e.clientY - r.top) / r.height) * 2 + 1);
  const p = pick();
  if (p && p.clickable) {
    emit("toggle", p.key);
    hov.value = p;
    showCard();
  }
}

// ───── 立体 ↔ 平面 ─────
function ease(t: number) {
  return t < 0.5 ? 4 * t * t * t : 1 - Math.pow(-2 * t + 2, 3) / 2;
}
function goMode(flat: boolean) {
  if (!camera || !controls) return;
  ridgeMemo.flat = flat;
  const f = flat ? fitF : fit3;
  if (reduced.value) {
    // 减少动态效果：快速淡出 → 换视角 → 淡入
    fading.value = true;
    setTimeout(() => {
      controls?.target.copy(f.T);
      setCam(flat ? PHI_FLAT : PHI_3D, f.dist);
      controls?.update();
      if (!running) tick();
      fading.value = false;
    }, 140);
    return;
  }
  const off = camera.position.clone().sub(controls.target);
  sph.setFromVector3(off);
  tween = { t0: performance.now(), dur: 1400, phi0: sph.phi, phi1: flat ? PHI_FLAT : PHI_3D, r0: sph.radius, r1: f.dist, T0: controls.target.clone(), T1: f.T.clone() };
  if (!running) start();
}
function toggleMode() {
  goMode(FLAT < 0.5);
}

// ───── 渲染循环 ─────
function smooth(x: number, a: number, b: number) {
  const t = Math.min(1, Math.max(0, (x - a) / (b - a)));
  return t * t * (3 - 2 * t);
}

function tick() {
  if (!renderer || !scene || !camera || !controls || !mat || !wrap.value) return;
  const now = performance.now();
  if (tween) {
    const k = Math.min(1, (now - tween.t0) / tween.dur),
      e = ease(k);
    controls.target.lerpVectors(tween.T0, tween.T1, e);
    setCam(tween.phi0 + (tween.phi1 - tween.phi0) * e, tween.r0 + (tween.r1 - tween.r0) * e);
    if (k >= 1) tween = null;
  }
  controls.update();
  const g = reduced.value ? 1 : Math.min(1, (now - T0) / 1500);
  GROW = 1 - Math.pow(1 - g, 3);
  const u = mat.uniforms;
  u.uGrow.value = GROW;
  u.uTime.value = reduced.value ? 0 : (now - Tstart) / 1000;
  u.uFlow.value = reduced.value ? 0 : 1;
  const lo = Math.max(0, (GROW - 0.75) / 0.25);
  if (Math.abs(lo - labOpacity.value) > 0.01 || (lo === 1 && labOpacity.value !== 1)) labOpacity.value = lo;
  if (mdirty) {
    mdirty = false;
    const p = pick();
    if (p !== hov.value) hov.value = p;
    if (p) {
      u.uHov.value.set(p.x, p.z, p.r);
      showCard();
    }
  }
  u.uHovA.value += ((hov.value ? 1 : 0) - u.uHovA.value) * 0.18;
  // 视角越接近正上方，山越平：45° 以上是立体，转到 8° 以内完全变成平面图
  FLAT = 1 - smooth(controls.getPolarAngle(), 0.14, 0.78);
  u.uFlat.value = FLAT;
  u.uFlatF.value = FLAT;
  const kx = Math.round(FLAT * 58 * 10) / 10;
  if (kx !== knobX.value) knobX.value = kx;
  if (flatOn.value !== FLAT >= 0.5) flatOn.value = FLAT >= 0.5;
  renderer.render(scene, camera);
  placeAll(wrap.value.clientWidth, wrap.value.clientHeight);
}

function loop() {
  if (!running) return;
  tick();
  raf = requestAnimationFrame(loop);
}
function start() {
  if (running || !renderer) return;
  if (props.paused || document.hidden) {
    tick(); // 停着的时候也画一帧（比如切回主题、数据刚变）
    return;
  }
  running = true;
  raf = requestAnimationFrame(loop);
}
function stop() {
  running = false;
  cancelAnimationFrame(raf);
}
function syncRunning() {
  if (props.paused || document.hidden) stop();
  else start();
}

function resize() {
  const el = wrap.value;
  if (!el || !renderer || !camera || !controls) return;
  const w = Math.max(1, el.clientWidth),
    h = Math.max(1, el.clientHeight);
  renderer.setSize(w, h, false);
  camera.aspect = w / h;
  camera.updateProjectionMatrix();
  // 窗口形状变了：重新取景（回到当前模式的默认视角）
  if (!tween) resetCamera();
  measureLabels();
  if (!running) tick();
}

// ───── 数据 → 地形 ─────
const sig = computed(() => layoutSig(props.mountains, props.freeBytes));
function applyData() {
  const s = sig.value;
  if (s === curSig) return;
  curSig = s;
  const next = layoutRidge(props.mountains, props.freeBytes);
  // 扫描中（没有山）：清掉记录，扫完一定升起一次；数据和上次升起时一样（比如从清理页回来）：直接显示
  const rise = s !== "" && s !== ridgeMemo.risenSig && !reduced.value;
  ridgeMemo.risenSig = s;
  build(next, rise);
  if (reduced.value && s !== "") {
    fading.value = true;
    setTimeout(() => (fading.value = false), 30);
  }
  if (!running) tick();
}
watch(sig, applyData);
const selSig = computed(() =>
  Object.entries(props.sel)
    .map(([k, v]) => `${k}:${v}`)
    .sort()
    .join(";"),
);
watch(selSig, () => {
  recomputeClr();
  if (!running) tick();
});
watch(
  () => props.paused,
  () => syncRunning(),
);
watch(
  () => props.narrow,
  () => {
    void nextTick(() => resize());
  },
);
function onVis() {
  syncRunning();
}

onMounted(() => {
  if (glBroken.value || !initGL()) {
    fail();
    return;
  }
  const c = cv.value!;
  c.addEventListener("pointermove", onMove);
  c.addEventListener("pointerleave", onLeave);
  c.addEventListener("pointerdown", onDown);
  c.addEventListener("pointerup", onUp);
  document.addEventListener("visibilitychange", onVis);
  if (import.meta.env.DEV) (window as unknown as Record<string, unknown>).__ridge = {
      camera,
      controls,
      get frames() { return renderer?.info.render.frame ?? -1; },
      fit3,
      fitF,
      wrap: wrap.value,
      get flat() { return FLAT; },
      get grow() { return GROW; },
      // 截图脚本用：每座山山顶在屏幕上的位置
      peaks: () => {
        const r = wrap.value!.getBoundingClientRect();
        const s = (1 - FLAT * 0.985) * GROW;
        return L.peaks.map((p) => ({ key: p.key, tier: p.tier, name: p.name, xy: project(p.x + p.lean[0] * p.r * 0.25, p.h * s * 0.8, p.z + p.lean[1] * p.r * 0.25, r.width, r.height).map((v, i) => v + (i ? r.top : r.left)) }));
      },
    };
  ro = new ResizeObserver(() => resize());
  ro.observe(wrap.value!);
  resize();
  applyData();
  // 字体加载完标签会变宽：重新量一次
  void document.fonts?.ready.then(() => measureLabels());
  start();
});

onBeforeUnmount(() => {
  stop();
  ro?.disconnect();
  document.removeEventListener("visibilitychange", onVis);
  const c = cv.value;
  if (c) {
    c.removeEventListener("pointermove", onMove);
    c.removeEventListener("pointerleave", onLeave);
    c.removeEventListener("pointerdown", onDown);
    c.removeEventListener("pointerup", onUp);
    c.removeEventListener("webglcontextlost", onLost);
  }
  controls?.dispose();
  geo?.dispose();
  mesh?.geometry.dispose();
  mat?.dispose();
  renderer?.dispose();
  renderer?.forceContextLoss();
  renderer = null;
  scene = null;
  camera = null;
  controls = null;
  geo = null;
  mat = null;
  mesh = null;
});
</script>

<template>
  <div ref="wrap" class="ridge" :class="{ narrow, fading }">
    <canvas ref="cv" class="gl" :class="{ can: hov?.clickable }" aria-hidden="true"></canvas>
    <div v-if="!narrow" class="shade" aria-hidden="true"></div>
    <div class="labs" :style="{ opacity: labOpacity }" aria-hidden="true">
      <div
        v-for="p in layout.peaks"
        :key="p.key"
        :ref="setLab(p.key)"
        class="lab"
        :class="{ k: p.tier === 'keep', big: p.bytes >= maxBytes * 0.25 }"
      >
        <div class="n"><i :style="{ background: DOT[p.tier] }"></i>{{ p.name }}</div>
        <div class="s num">{{ gbNum(p.bytes) }} GB</div>
        <div class="stem"></div>
      </div>
      <div v-if="layout.lake" ref="lakeEl" class="lab lake">
        <div class="s">可用</div>
        <div class="v num">{{ gbNum(freeBytes) }} GB</div>
      </div>
    </div>
    <div v-if="hov" class="card" :style="cardStyle">
      <div class="h">
        <span>{{ hov.name }}</span><b class="num">{{ gbNum(hov.bytes) }} GB</b>
      </div>
      <span class="tag" :class="{ on: selOf(hov) > 0 }">{{ selOf(hov) > 0 ? `已选 · 清 ${gbNum(selOf(hov))} GB` : TIER[hov.tier] }}</span>
    </div>
    <button
      ref="modeEl"
      class="mode"
      role="switch"
      :aria-checked="flatOn"
      :aria-label="flatOn ? '平面视图（点一下换成立体）' : '立体视图（点一下换成平面）'"
      @click="toggleMode"
    >
      <span class="knob" :style="{ transform: `translateX(${knobX}px)` }"></span>
      <span class="opt" :class="{ on: !flatOn }"
        ><svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5"><path d="M1.5 13.5 6 5l3 5 2-3 3.5 6.5z" stroke-linejoin="round" /></svg>立体</span
      >
      <span class="opt" :class="{ on: flatOn }"
        ><svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4">
          <ellipse cx="8" cy="8" rx="6.5" ry="5" />
          <ellipse cx="8" cy="8" rx="3.8" ry="2.8" />
          <ellipse cx="8" cy="8" rx="1.3" ry="1" /></svg
        >平面</span
      >
    </button>
  </div>
</template>

<style scoped>
.ridge {
  position: absolute;
  inset: 0;
  overflow: hidden;
  background: #12171a;
}
.ridge.narrow {
  position: relative;
  inset: auto;
}
.gl {
  position: absolute;
  inset: 0;
  width: 100%;
  height: 100%;
  display: block;
  cursor: grab;
  transition: opacity 140ms linear;
}
.gl:active {
  cursor: grabbing;
}
.gl.can {
  cursor: pointer;
}
.fading .gl {
  opacity: 0;
}
/* 左栏叠在画面上：左边一条渐暗（样稿左边是空的暗底） */
.shade {
  position: absolute;
  left: 0;
  top: 0;
  bottom: 0;
  width: 46%;
  pointer-events: none;
  background: linear-gradient(90deg, #12171a 0%, rgba(18, 23, 26, 0.9) 34%, rgba(18, 23, 26, 0) 100%);
}

/* ── 标签：名字 + 大小 + 一根竖线指着山顶；后面垫一团暗色，不被线压住（样稿 body.ridge .lab） ── */
.labs {
  position: absolute;
  inset: 0;
  pointer-events: none;
  transition: opacity 120ms linear;
}
.lab {
  position: absolute;
  left: 0;
  top: 0;
  visibility: hidden;
  text-align: center;
  white-space: nowrap;
  padding: 9px 22px 0;
  background: radial-gradient(ellipse closest-side, rgba(18, 23, 26, 0.94) 58%, rgba(18, 23, 26, 0) 100%);
  will-change: transform;
}
.lab .n {
  font-size: 13.5px;
  font-weight: var(--w-med);
  color: #e9eeea;
  text-shadow:
    0 0 4px #12171a,
    0 0 6px #12171a,
    0 0 10px #12171a,
    0 0 14px #12171a,
    0 0 18px #12171a;
}
.lab.big .n {
  font-size: 15px;
}
.lab.k .n {
  color: #cfd6d1;
}
.lab .n i {
  display: inline-block;
  width: 6px;
  height: 6px;
  border-radius: 50%;
  margin-right: 5px;
  vertical-align: 2px;
}
.lab .s {
  font-size: 12px;
  color: #a3aea8;
  text-shadow:
    0 0 4px #12171a,
    0 0 8px #12171a,
    0 0 12px #12171a,
    0 0 16px #12171a;
}
.lab .stem {
  width: 1px;
  height: 18px;
  margin: 3px auto 0;
  background: #e9eeea;
  opacity: 0.35;
}
.lab.lake {
  background: none;
  padding: 0;
}
.lab.lake .s {
  color: #6b766f;
}
.lab.lake .v {
  font-family: var(--display);
  font-weight: 200;
  font-size: 30px;
  line-height: 1.15;
  color: #8fd0e0;
  text-shadow: 0 0 6px #12171a;
}

/* ── 悬停卡片（样稿 body.ridge .card） ── */
.card {
  position: absolute;
  z-index: 6;
  pointer-events: none;
  min-width: 170px;
  padding: 12px 15px;
  border-radius: 12px;
  background: #1a2125;
  color: #aab3ad;
  font-size: 12.5px;
  line-height: 1.6;
  white-space: nowrap;
  box-shadow:
    0 12px 40px rgba(0, 0, 0, 0.5),
    0 0 0 1px rgba(255, 255, 255, 0.06);
}
.card .h {
  display: flex;
  align-items: baseline;
  gap: 18px;
  font-size: 15px;
  color: #e9eeea;
}
.card .h b {
  margin-left: auto;
  font-weight: 400;
}
.card .tag {
  display: inline-block;
  margin-top: 7px;
  height: auto;
  padding: 1px 8px;
  border-radius: 9px;
  font-size: 11px;
  font-weight: var(--w-med);
  color: #aab3ad;
  background: #252e33;
}
.card .tag.on {
  background: #d6f24a;
  color: #12171a;
}

/* ── 右上角「立体 / 平面」开关（样稿 .mode） ── */
.mode {
  position: absolute;
  top: 58px;
  right: 28px;
  z-index: 6;
  display: flex;
  align-items: center;
  padding: 3px;
  border-radius: 20px;
  background: #1e2629;
  font-size: 13px;
  color: #aab3ad;
  user-select: none;
}
.narrow .mode {
  top: 8px;
  right: 8px;
}
.mode .opt {
  position: relative;
  z-index: 1;
  width: 58px;
  height: 30px;
  display: flex;
  align-items: center;
  justify-content: center;
  gap: 5px;
  transition: color 0.3s;
}
.mode .opt.on {
  color: #12171a;
}
.mode .knob {
  position: absolute;
  top: 3px;
  left: 3px;
  width: 58px;
  height: 30px;
  border-radius: 15px;
  background: #e9eeea;
}
.mode svg {
  width: 14px;
  height: 14px;
}
.mode:focus-visible {
  outline-offset: 3px;
}
</style>
