<script setup lang="ts">
// 首页：左重右轻。左边“可放心清理”大数字 + 分类小字 + 主按钮 + 文字链接；右边所扫盘的竖向容量柱。
// 可点的只有：清理、看看都是什么、设置（标题栏）+ 底栏的主题切换 + 盘名下拉（有不止一个固定盘时，阶段 J）。
// 一打开就自动扫描 C 盘，扫描时同一个布局显示进度。窄窗口 / 竖屏（阶段 J §3.7）：大数字在上，容量柱横放在下面。
// 主题 D「山脊」：右侧整块换成山脊线视图（RidgeView，铺满整页，左栏叠在上面），容量柱不显示；
// 左栏是「清理后可用」大数字 + 清理按钮（直接打开确认弹层）+「先看清单」。WebGL 不可用时退回 A/B/C 的布局（容量柱）。
import { computed, onBeforeUnmount, onMounted, ref } from "vue";
import CapacityColumn, { type ColSeg } from "../components/CapacityColumn.vue";
import RidgeView from "../components/RidgeView.vue";
import { gbNum } from "../capacity";
import { CLEAN_CAT_NAME, driveName, interruptedCause, interruptedLine, whenText } from "../labels";
import { NARROW_QUERY, useMedia } from "../layout";
import type { DriveInfo } from "../api";
import { leftColWidth, pickMountains } from "../ridge/model";
import { glBroken } from "../ridge/state";
import { elapsedText, filesCount, scanSegs } from "../scanview";
import { THEMES, setTheme, theme } from "../theme";
import {
  actEnv,
  canCheck,
  cancelling,
  candidates,
  checkedBytes,
  checkedGroups,
  doCancel,
  doDismissInterrupted,
  doPreview,
  doScan,
  drive,
  drives,
  execPhase,
  forceAsk,
  goExplore,
  interrupted,
  message,
  page,
  phase,
  previewBusy,
  progress,
  report,
  reviewBytes,
  safeByCat,
  safeBytes,
  safeGroups,
  scanFinishedAt,
  scanRoot,
  selBytes,
  summary,
  switchDrive,
  toggleGroup,
} from "../store";

const narrow = useMedia(NARROW_QUERY);

// ── 盘名 + 换盘下拉（只有固定盘 > 1 个时才是下拉） ──
const curRoot = computed(() => summary.value?.root ?? scanRoot.value);
const dname = computed(() => driveName(curRoot.value));
const canSwitch = computed(() => drives.value.length > 1);
const isCur = (d: DriveInfo) => curRoot.value.toUpperCase().startsWith(d.root.toUpperCase());
const menu = ref(false);
function pick(d: DriveInfo) {
  menu.value = false;
  if (!isCur(d)) void switchDrive(d.root);
}
// ── 上次清理中断（阶段 J §3 决定 0）：一行小字，点开看时间 / 处理了多少 / 原因，「知道了」收起 ──
const intrOpen = ref(false);
const gbOf = (b: number) => gbNum(b) + " GB";
function onDoc(e: Event) {
  if (intrOpen.value && !(e instanceof MouseEvent && (e.target as Element | null)?.closest?.(".intr"))) {
    if (!(e instanceof KeyboardEvent) || e.key === "Escape") intrOpen.value = false;
  }
  if (!menu.value) return;
  if (e instanceof KeyboardEvent && e.key !== "Escape") return;
  if (e instanceof MouseEvent && (e.target as Element | null)?.closest?.(".drv-wrap")) return;
  menu.value = false;
}
onMounted(() => {
  document.addEventListener("mousedown", onDoc);
  document.addEventListener("keydown", onDoc);
});
onBeforeUnmount(() => {
  document.removeEventListener("mousedown", onDoc);
  document.removeEventListener("keydown", onDoc);
});

// 还没开始（启动那一瞬间）也按“扫描中”显示；扫描失败 / 取消（有错误提示）时显示“重新扫描”
const scanning = computed(() => phase.value === "scanning" || (phase.value === "idle" && !summary.value && !message.value));

const total = computed(() => summary.value?.total_bytes ?? drive.value?.total_bytes ?? 0);
const free = computed(() => summary.value?.free_bytes ?? drive.value?.free_bytes ?? 0);
const used = computed(() => summary.value?.used_bytes ?? Math.max(0, total.value - free.value));
const usedPct = computed(() => (total.value ? Math.round((used.value * 100) / total.value) : 0));

// 扫描中不显示扫描字节（去重前的原始数，可能比整个盘还大）：大数字是看过的文件数，容量柱只画剩余 / 已用（阶段 H）
const scanCount = computed(() => filesCount(progress.value?.files ?? 0));
const bigNumber = computed(() => (scanning.value ? scanCount.value.n : gbNum(safeBytes.value)));
const bigUnit = computed(() => (scanning.value ? scanCount.value.u : "GB"));

const segs = computed<ColSeg[]>(() => {
  if (scanning.value) return scanSegs(free.value, used.value);
  const safe = safeBytes.value;
  const review = Math.min(reviewBytes.value, Math.max(0, used.value - safe));
  return [
    { key: "free", kind: "free", label: "剩余", bytes: free.value },
    { key: "safe", kind: "safe", label: "可放心清理", bytes: safe },
    { key: "review", kind: "review", label: "需你判断", bytes: review },
    { key: "keep", kind: "keep", label: "其他", bytes: Math.max(0, used.value - safe - review), note: "系统 · 程序 · 你的文件" },
  ];
});

const split = computed(() => safeByCat.value.slice(0, 4).map(([c, b]) => ({ name: CLEAN_CAT_NAME[c], v: gbNum(b) })));

const foot = computed(() => {
  if (scanning.value) return null;
  const s = summary.value;
  if (!s) return null;
  const secs = Math.max(1, Math.round(s.duration_ms / 1000));
  const d = scanFinishedAt.value ? new Date(scanFinishedAt.value) : new Date();
  const today = new Date().toDateString() === d.toDateString();
  const hm = `${String(d.getHours()).padStart(2, "0")}:${String(d.getMinutes()).padStart(2, "0")}`;
  return { dur: secs >= 60 ? `${Math.floor(secs / 60)} 分 ${secs % 60} 秒` : `${secs} 秒`, when: today ? `今天 ${hm}` : `${d.getMonth() + 1} 月 ${d.getDate()} 日 ${hm}` };
});
const expired = computed(() => actEnv.value?.expired_batches ?? 0);

// ── 主题 D「山脊」 ──
const ridge = computed(() => theme.value === "D" && !glBroken.value);
/** 山：可清的 = 候选（safe 前 10 / review 前 8），别动的 = top_keep 前 8；扫描中没有山 */
const mountains = computed(() => (scanning.value || !summary.value ? [] : pickMountains(candidates.value, summary.value.tiers?.top_keep ?? [], canCheck)));
/** 亮绿：勾选的组 → 算进去的字节 */
const selMap = computed<Record<string, number>>(() => Object.fromEntries(checkedGroups.value.map((g) => [g.key, selBytes(g)])));
/** 确认弹层 / 二次确认开着时山脊线停下不画 */
const ridgePaused = computed(() => !!report.value || execPhase.value !== "idle" || !!forceAsk.value);
const afterFree = computed(() => free.value + checkedBytes.value);
const drvLetter = computed(() => /^([A-Za-z]):/.exec(curRoot.value.trim())?.[1]?.toUpperCase() ?? "");
const drvLine = computed(() => `${drvLetter.value ? `本地磁盘 ${drvLetter.value}:` : "磁盘"} · 共 ${gbNum(total.value)} GB`);
const leftW = ref(leftColWidth(window.innerWidth));
function onResize() {
  leftW.value = leftColWidth(window.innerWidth);
}
onMounted(() => window.addEventListener("resize", onResize));
onBeforeUnmount(() => window.removeEventListener("resize", onResize));
</script>

<template>
  <div class="home" :class="{ scanning, rg: ridge }" :style="ridge ? { '--rg-left': leftW + 'px' } : undefined">
    <!-- ───── 主题 D「山脊」：山脊线铺满整页，左栏叠在上面（窄窗口：左栏在上，山脊线在下） ───── -->
    <template v-if="ridge">
      <RidgeView
        class="rg-view"
        :mountains="mountains"
        :free-bytes="free"
        :sel="selMap"
        :paused="ridgePaused"
        :narrow="narrow"
        @toggle="toggleGroup"
      />
      <section class="rg-left">
        <div class="rg-drive drv-wrap">
          <button
            v-if="canSwitch"
            class="drv rg-drv"
            :class="{ open: menu }"
            aria-haspopup="menu"
            :aria-expanded="menu"
            :aria-label="'换盘：' + dname"
            @click="menu = !menu"
          >
            {{ drvLine }}<svg class="i chev" viewBox="0 0 24 24"><path d="m6 9 6 6 6-6" /></svg>
          </button>
          <span v-else class="rg-drv-t">{{ drvLine }}</span>
          <div v-if="menu" class="drv-menu" role="menu">
            <button
              v-for="d in drives"
              :key="d.root"
              class="drv-row"
              :class="{ on: isCur(d) }"
              role="menuitemradio"
              :aria-checked="isCur(d)"
              @click="pick(d)"
            >
              <b>{{ driveName(d.root) }}</b><span class="num">剩 {{ gbNum(d.free_bytes) }} GB</span>
              <svg v-if="isCur(d)" class="i ok" viewBox="0 0 24 24"><path d="M20 6 9 17l-5-5" /></svg>
            </button>
          </div>
        </div>
        <template v-if="scanning">
          <div class="rg-metric">正在扫描<span class="num">{{ elapsedText(progress?.elapsed_ms ?? 0) }}</span></div>
          <div class="rg-num">
            <span class="num">{{ scanCount.n }}</span><small>{{ scanCount.u }}</small>
          </div>
          <div class="rg-actions">
            <button class="link rg-ghost" :disabled="cancelling" @click="doCancel">{{ cancelling ? "正在取消" : "取消" }}</button>
          </div>
        </template>
        <template v-else-if="summary">
          <div class="rg-metric">清理后可用</div>
          <div class="rg-num">
            <span class="num">{{ gbNum(afterFree) }}</span><small>GB</small>
          </div>
          <div class="rg-cap">现在 <b class="num">{{ gbNum(free) }} GB</b></div>
          <div class="rg-actions">
            <button class="btn rg-btn" :disabled="checkedBytes <= 0 || previewBusy || execPhase !== 'idle'" @click="doPreview">
              清理<span class="num">{{ gbNum(checkedBytes) }} GB</span>
            </button>
            <button class="link rg-ghost" @click="page = 'cleanup'">先看清单</button>
          </div>
        </template>
        <template v-else>
          <div class="rg-actions">
            <button class="btn rg-btn" @click="doScan">重新扫描</button>
          </div>
        </template>
        <div class="rg-legend" aria-hidden="true">
          <span><i class="sw-line"></i>一条线 = 一层高度</span>
          <span><i class="sw-line lime"></i>亮绿 · 已选可清</span>
          <span><i class="d3"><b class="safe"></b><b class="review"></b><b class="keep"></b></i>可清 · 要判断 · 别动</span>
        </div>
      </section>
    </template>

    <template v-else>
    <div class="panel"></div>
    <section class="hero">
      <div class="hero-in">
        <!-- C 主题插画：文件块从柱顶被弹出去 -->
        <svg class="deco" width="230" height="104" viewBox="0 0 200 92" fill="none" stroke="#141412" stroke-width="2" stroke-linejoin="round" aria-hidden="true">
          <rect x="18" y="44" width="30" height="24" rx="5" fill="#FF8A76" transform="rotate(-18 33 56)" />
          <rect x="70" y="14" width="34" height="26" rx="5" fill="#fff" transform="rotate(12 87 27)" />
          <path d="M78 24h18M78 30h12" transform="rotate(12 87 27)" />
          <rect x="128" y="34" width="26" height="22" rx="5" fill="#D4F24C" transform="rotate(-8 141 45)" />
          <path d="M58 70l8-10M112 60l10-8M40 30l4-8" stroke-linecap="round" />
          <path d="M176 18l3 7 7 3-7 3-3 7-3-7-7-3 7-3z" fill="#141412" />
        </svg>
        <div class="eyebrow">
          <span class="dot safe"></span>
          <template v-if="scanning">正在扫描<span class="cnt num">{{ elapsedText(progress?.elapsed_ms ?? 0) }}</span></template>
          <template v-else>可放心清理<span class="cnt num">{{ safeGroups.length }} 项</span></template>
        </div>
        <div class="big">
          <span class="n display num">{{ bigNumber }}</span><span class="u" :class="{ cjk: scanning }">{{ bigUnit }}</span>
        </div>
        <div v-if="scanning" class="split scan-path mono">{{ progress?.current_path || curRoot }}</div>
        <div v-else class="split">
          <span v-for="s in split" :key="s.name">{{ s.name }}<b class="num">{{ s.v }}</b></span>
        </div>
        <div class="actions">
          <template v-if="scanning">
            <button class="link" :disabled="cancelling" @click="doCancel">{{ cancelling ? "正在取消" : "取消" }}</button>
          </template>
          <template v-else-if="summary">
            <button class="btn" :disabled="safeBytes <= 0 && reviewBytes <= 0" @click="page = 'cleanup'">
              清理 <span class="num">{{ gbNum(safeBytes) }} GB</span>
            </button>
            <button class="link" @click="goExplore">
              看看都是什么<svg class="i" viewBox="0 0 24 24" style="width: 16px; height: 16px"><path d="M5 12h14" /><path d="m12 5 7 7-7 7" /></svg>
            </button>
          </template>
          <template v-else>
            <button class="btn" @click="doScan">重新扫描</button>
          </template>
        </div>
      </div>
    </section>

    <section class="disk">
      <div class="disk-h">
        <div class="drv-wrap">
          <button
            v-if="canSwitch"
            class="lbl drv"
            :class="{ open: menu }"
            aria-haspopup="menu"
            :aria-expanded="menu"
            :aria-label="'换盘：' + dname"
            @click="menu = !menu"
          >
            {{ dname }}<svg class="i chev" viewBox="0 0 24 24"><path d="m6 9 6 6 6-6" /></svg>
          </button>
          <span v-else class="lbl">{{ dname }}</span>
          <div v-if="menu" class="drv-menu" role="menu">
            <button
              v-for="d in drives"
              :key="d.root"
              class="drv-row"
              :class="{ on: isCur(d) }"
              role="menuitemradio"
              :aria-checked="isCur(d)"
              @click="pick(d)"
            >
              <b>{{ driveName(d.root) }}</b><span class="num">剩 {{ gbNum(d.free_bytes) }} GB</span>
              <svg v-if="isCur(d)" class="i ok" viewBox="0 0 24 24"><path d="M20 6 9 17l-5-5" /></svg>
            </button>
          </div>
        </div>
        <span class="pct">已用 <b class="num">{{ usedPct }}%</b></span>
      </div>
      <div class="disk-read">
        <span class="a num">{{ gbNum(used) }}</span><span class="b num">/ {{ gbNum(total) }} GB</span>
      </div>
      <div class="colwrap">
        <CapacityColumn
          :segs="segs"
          :horizontal="narrow"
          :after-bytes="scanning ? undefined : free + safeBytes"
          :after-value="gbNum(free + safeBytes) + ' GB'"
        />
      </div>
    </section>
    </template>

    <div class="foot">
      <span v-if="interrupted" class="intr">
        <button class="intr-btn" :aria-expanded="intrOpen" @click="intrOpen = !intrOpen">
          <span class="dot review"></span>{{ interruptedLine(interrupted) }}<svg class="i" viewBox="0 0 24 24"><path :d="intrOpen ? 'm18 15-6-6-6 6' : 'm9 18 6-6-6-6'" /></svg>
        </button>
        <span v-if="intrOpen" class="intr-pop" role="dialog" aria-label="上次清理中断">
          <span class="ir"><i>开始</i><b class="num">{{ whenText(interrupted.started) }}</b></span>
          <span class="ir"><i>已处理</i><b class="num">{{ interrupted.processed.toLocaleString("zh-CN") }} / {{ interrupted.total.toLocaleString("zh-CN") }} 个 · {{ gbOf(interrupted.processed_bytes) }}</b></span>
          <span class="ir"><i>原因</i><b :title="interrupted.exit_code ? `退出码 ${interrupted.exit_code}` : undefined">{{ interruptedCause(interrupted) }}</b></span>
          <button class="ok" @click="intrOpen = false; void doDismissInterrupted()">知道了</button>
        </span>
        <i v-if="foot || scanning">/</i>
      </span>
      <template v-if="foot">
        <span>扫描完成</span><i>/</i><span class="num">{{ foot.dur }}</span><i>/</i><span class="num">{{ foot.when }}</span>
        <template v-if="expired"><i>/</i><button class="foot-link" @click="page = 'quarantine'">暂存区 {{ expired }} 批到期</button></template>
      </template>
      <span v-else-if="scanning">约需 1 分钟</span>
      <span class="themes" role="radiogroup" aria-label="主题">
        <button
          v-for="t in THEMES"
          :key="t.id"
          class="sw"
          :class="['sw-' + t.id, { on: theme === t.id }]"
          role="radio"
          :aria-checked="theme === t.id"
          :aria-label="'主题：' + t.name"
          :title="t.name"
          @click="setTheme(t.id)"
        ></button>
      </span>
    </div>

  </div>
</template>

<style scoped>
.home {
  --hero-top: clamp(150px, 23.5vh, 212px);
  --big: min(300px, 21vw, 33vh);
}
/* ── 左：主角 ── */
.hero {
  position: absolute;
  left: 0;
  top: 0;
  bottom: 0;
  width: 62%;
}
.hero-in {
  position: absolute;
  left: var(--gutter);
  top: var(--hero-top);
}
.eyebrow {
  display: flex;
  align-items: center;
  gap: 10px;
  font-size: var(--fs-group);
  font-weight: var(--w-med);
  color: var(--ink2);
}
.eyebrow .cnt {
  font-size: var(--fs-sub);
  color: var(--ink3);
  font-weight: var(--w-reg);
  margin-left: 4px;
}
.big {
  display: flex;
  align-items: baseline;
  gap: 18px;
  margin-top: 22px;
  color: var(--ink);
  white-space: nowrap;
}
.big .n {
  font-size: var(--big);
}
.big .u {
  font-family: var(--ui);
  font-size: 40px;
  font-weight: var(--w-med);
  color: var(--ink2);
  letter-spacing: 0.02em;
}
.scanning .big .n {
  color: var(--ink3);
}
.split {
  margin-top: 34px;
  display: flex;
  font-size: var(--fs-sub);
  color: var(--ink3);
  min-height: 21px;
}
.split span {
  padding: 0 clamp(10px, 1.25vw, 18px);
  border-left: 1px solid var(--line);
}
.split span:first-child {
  padding-left: 0;
  border-left: 0;
}
.split b {
  font-weight: var(--w-med);
  color: var(--ink);
  font-size: 15px;
  margin-left: 6px;
}
.split.scan-path {
  display: block;
  max-width: 560px;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
  font-size: 12px;
}
.actions {
  margin-top: 48px;
  display: flex;
  align-items: center;
  gap: 32px;
  min-height: 52px;
}
.foot {
  position: absolute;
  left: var(--gutter);
  bottom: 30px;
  font-size: var(--fs-meta);
  color: var(--ink3);
  display: flex;
  align-items: center;
  gap: 14px;
  white-space: nowrap;
}
.foot i {
  font-style: normal;
  color: var(--line2);
}
.foot-link {
  color: var(--review-label);
  text-decoration: underline;
  text-underline-offset: 3px;
}
.themes {
  margin-left: 22px;
  display: flex;
  gap: 8px;
}
.sw {
  width: 16px;
  height: 16px;
  border-radius: 50%;
  border: 1px solid var(--line2);
  position: relative;
  transition: transform var(--dur-1) var(--ease);
}
.sw:hover {
  transform: scale(1.12);
}
.sw.on {
  box-shadow: 0 0 0 2px var(--bg), 0 0 0 3.5px var(--ink2);
}
.sw-A {
  background: linear-gradient(135deg, #fbfaf7 50%, #1f6b50 50%);
}
.sw-B {
  background: linear-gradient(135deg, #1b1713 50%, #ebc47a 50%);
}
.sw-C {
  background: linear-gradient(135deg, #d4f24c 50%, #141412 50%);
  border-color: #141412;
}
.sw-D {
  background:
    repeating-linear-gradient(180deg, transparent 0 3px, rgba(233, 238, 234, 0.5) 3px 4px) 0 0 / 100% 50% no-repeat,
    linear-gradient(135deg, #12171a 50%, #d6f24a 50%);
}

/* ───────── 主题 D「山脊」：左栏叠在山脊线上（尺寸、字号照样稿 body.ridge .left） ───────── */
.home.rg {
  --rg-pad: 56px;
}
.rg-left {
  position: absolute;
  left: 0;
  top: var(--titlebar);
  bottom: 0;
  width: var(--rg-left);
  padding: 40px 0 0 var(--rg-pad);
  display: flex;
  flex-direction: column;
  align-items: flex-start;
  z-index: 2;
  /* 空白处让给下面的山脊线（拖动旋转） */
  pointer-events: none;
}
.rg-left > * {
  pointer-events: auto;
}
.rg-drv-t,
.rg-drv {
  font-size: 12px;
  color: var(--ink3);
  letter-spacing: 1px;
  white-space: nowrap;
}
.rg-drv {
  margin-left: -8px;
}
.rg-drv .chev {
  width: 14px;
  height: 14px;
}
.rg-metric {
  margin-top: 28px;
  font-size: 12.5px;
  color: var(--ink3);
  letter-spacing: 0.5px;
  display: flex;
  align-items: baseline;
  gap: 10px;
}
.rg-metric .num {
  font-size: 12px;
}
.rg-num {
  margin-top: 8px;
  display: flex;
  align-items: baseline;
  white-space: nowrap;
  color: var(--ink);
}
.rg-num .num {
  font-family: var(--display);
  font-weight: 300;
  font-size: 72px;
  line-height: 0.95;
  letter-spacing: -2px;
}
.rg-num small {
  margin-left: 8px;
  font-size: 28px;
  font-weight: 300;
  color: var(--ink2);
}
.scanning .rg-num .num {
  color: var(--ink3);
}
.scanning .rg-num small {
  font-size: 20px;
  color: var(--ink3);
}
.rg-cap {
  margin-top: 16px;
  font-size: 13px;
  color: var(--ink3);
}
.rg-cap b {
  font-weight: var(--w-reg);
  color: var(--ink2);
}
.rg-actions {
  margin-top: 24px;
  display: flex;
  align-items: center;
  gap: 20px;
  min-height: 46px;
}
.rg-btn {
  height: 46px;
  padding: 0 26px;
  border-radius: 23px;
  font-size: 15px;
  font-weight: var(--w-semi);
  gap: 12px;
}
.rg-btn .num {
  font-weight: var(--w-reg);
  font-size: 17px;
}
.rg-ghost {
  font-size: 13px;
  font-weight: var(--w-reg);
  color: var(--ink2);
  text-decoration-color: var(--ink3);
  text-underline-offset: 4px;
}
.rg-ghost:hover {
  color: var(--ink);
}
.rg-legend {
  position: absolute;
  left: var(--rg-pad);
  bottom: 74px;
  display: flex;
  flex-direction: column;
  gap: 10px;
  font-size: 12.5px;
  color: var(--ink2);
  white-space: nowrap;
}
.rg-legend span {
  display: flex;
  align-items: center;
}
.rg-legend .sw-line {
  display: inline-block;
  width: 26px;
  height: 10px;
  border-radius: 5px;
  margin-right: 10px;
  border: 1px solid #2a3337;
  background: repeating-linear-gradient(180deg, #e9eeea 0 1px, transparent 1px 4px) #12171a;
}
.rg-legend .sw-line.lime {
  background: repeating-linear-gradient(180deg, #d6f24a 0 1px, transparent 1px 4px) #12171a;
}
.rg-legend .d3 {
  display: inline-flex;
  gap: 4px;
  width: 26px;
  margin-right: 10px;
}
.rg-legend .d3 b {
  width: 6px;
  height: 6px;
  border-radius: 50%;
}
.rg-legend .d3 .safe {
  background: #d6f24a;
}
.rg-legend .d3 .review {
  background: #ff8a73;
}
.rg-legend .d3 .keep {
  background: #7c8780;
}
.home.rg .foot {
  left: var(--rg-pad);
  z-index: 3;
}

/* ── 上次清理中断：一行小字 + 点开的小卡片 ── */
.intr {
  position: relative;
  display: inline-flex;
  align-items: center;
  gap: 14px;
}
.intr-btn {
  display: inline-flex;
  align-items: center;
  gap: 7px;
  font-size: var(--fs-meta);
  color: var(--review-label);
  font-weight: var(--w-med);
}
.intr-btn .dot {
  width: 7px;
  height: 7px;
}
.intr-btn .i {
  width: 13px;
  height: 13px;
  opacity: 0.7;
}
.intr-btn:hover {
  text-decoration: underline;
  text-underline-offset: 3px;
}
.intr-pop {
  position: absolute;
  left: -14px;
  bottom: calc(100% + 12px);
  z-index: 30;
  width: 300px;
  padding: 14px 16px 12px;
  display: flex;
  flex-direction: column;
  gap: 6px;
  background: var(--surface);
  border-radius: var(--r-lg);
  box-shadow: var(--shadow-pop);
  white-space: nowrap;
  animation: menu-in var(--dur-2) var(--ease);
}
[data-theme="C"] .intr-pop {
  border: 2px solid #141412;
  box-shadow: 4px 4px 0 #141412;
}
.intr-pop .ir {
  display: flex;
  align-items: baseline;
  gap: 12px;
  font-size: var(--fs-sub);
}
.intr-pop .ir i {
  font-style: normal;
  width: 44px;
  flex: none;
  color: var(--ink3);
  font-size: var(--fs-meta);
}
.intr-pop .ir b {
  font-weight: var(--w-med);
  color: var(--ink);
  overflow: hidden;
  text-overflow: ellipsis;
}
.intr-pop .ok {
  align-self: flex-end;
  margin-top: 6px;
  height: 28px;
  padding: 0 14px;
  border-radius: var(--r-pill);
  border: var(--bw) solid var(--line2);
  font-size: var(--fs-sub);
  font-weight: var(--w-semi);
  color: var(--ink);
}
.intr-pop .ok:hover {
  background: var(--hover);
}
[data-theme="C"] .intr-pop .ok {
  box-shadow: 2px 2px 0 #141412;
}
[data-theme="C"] .intr-pop .ok:hover {
  background: var(--accent);
}
[data-theme="C"] .intr-btn {
  color: #141412;
}
[data-theme="C"] .intr-btn .dot {
  border: 1.5px solid #141412;
}

/* ── 右：所扫盘的容量柱 ── */
.disk {
  position: absolute;
  left: max(560px, 61.4%);
  right: 56px;
  top: 96px;
  bottom: 92px;
  display: flex;
  flex-direction: column;
}
.disk-h {
  display: flex;
  align-items: baseline;
  gap: 14px;
}
.disk-h .lbl {
  font-size: var(--fs-group);
  font-weight: var(--w-semi);
  color: var(--ink);
}
.disk-h .pct {
  margin-left: auto;
  font-size: var(--fs-sub);
  color: var(--ink2);
}
.disk-h .pct b {
  font-weight: var(--w-semi);
  color: var(--review-ink);
}
[data-theme="A"] .disk-h .pct b {
  color: var(--review-ink);
}
.disk-read {
  margin-top: 6px;
  display: flex;
  align-items: baseline;
  gap: 10px;
  color: var(--ink);
}
.disk-read .a {
  font-family: var(--display);
  font-weight: var(--display-w);
  letter-spacing: var(--display-track);
  font-variation-settings: var(--display-vs);
  font-size: 80px;
  line-height: 1;
}
.disk-read .b {
  font-size: 26px;
  color: var(--ink3);
  font-weight: var(--w-med);
}
[data-theme="B"] .disk-read .a {
  font-weight: 300;
}
.colwrap {
  flex: 1;
  min-height: 240px;
  margin-top: 34px;
}

/* ── C 主题装饰：左侧大色块 + 右上插画 ── */
.panel,
.deco {
  display: none;
}
[data-theme="C"] .panel {
  display: block;
  position: absolute;
  left: 20px;
  top: 56px;
  bottom: 20px;
  width: calc(max(560px, 61.4%) - 184px);
  max-width: 700px;
  background: var(--accent);
  border: 2px solid #141412;
  border-radius: 28px;
  box-shadow: 6px 6px 0 #141412;
}
[data-theme="C"] .panel::after {
  content: "";
  position: absolute;
  inset: 0;
  border-radius: 26px;
  opacity: 0.5;
  background: radial-gradient(rgba(20, 20, 18, 0.18) 1px, transparent 1.3px) 0 0 / 16px 16px;
}
/* 插画在 hero-in 里面（窄窗口时跟着内容走）；宽窗口时位置按整页算：.home 占满视口宽，61.4% = 61.4vw */
[data-theme="C"] .deco {
  display: block;
  position: absolute;
  left: calc(min(470px, max(560px, 61.4vw) - 414px) - var(--gutter));
  top: calc(112px - var(--hero-top));
}
[data-theme="C"] .eyebrow {
  font-family: var(--heading);
  font-weight: 700;
  font-size: 22px;
  color: #141412;
}
[data-theme="C"] .eyebrow .cnt {
  font-family: var(--ui);
  color: #141412;
  opacity: 0.6;
}
[data-theme="C"] .eyebrow .dot {
  width: 12px;
  height: 12px;
  background: #fff;
}
[data-theme="C"] .big .u {
  font-family: var(--display);
  font-weight: 800;
  font-variation-settings: "wdth" 75;
  color: #141412;
  font-size: 56px;
}
[data-theme="C"] .split {
  color: rgba(20, 20, 18, 0.62);
}
[data-theme="C"] .split span {
  border-color: rgba(20, 20, 18, 0.22);
}
[data-theme="C"] .split b {
  color: #141412;
}
[data-theme="C"] .disk-h .lbl {
  font-family: var(--heading);
  font-weight: 700;
  font-size: 22px;
}
[data-theme="C"] .disk-h .pct b {
  color: #141412;
}
[data-theme="C"] .foot {
  color: rgba(20, 20, 18, 0.55);
}
[data-theme="C"] .foot i {
  color: rgba(20, 20, 18, 0.3);
}
[data-theme="C"] .scanning .big .n,
[data-theme="C"] .home.scanning .big .n {
  color: rgba(20, 20, 18, 0.45);
}

/* 扫描中的单位是中文（“万个文件”）：展示字体只有数字，统一用界面字体 */
.home .big .u.cjk {
  font-family: var(--ui);
  font-style: normal;
  font-weight: var(--w-med);
  font-variation-settings: normal;
  font-size: 40px;
  color: var(--ink3);
  letter-spacing: 0.02em;
}

/* A：衬线大数字 + 斜体 GB；B：金色细体 + 柔光 */
[data-theme="A"] .big .n {
  font-size: calc(var(--big) * 1.1);
  margin-left: -8px;
}
[data-theme="A"] .big .u {
  font-family: var(--display);
  font-style: italic;
  font-weight: 400;
  font-size: 64px;
  color: var(--ink2);
  letter-spacing: 0;
}
[data-theme="B"] .big .n {
  font-size: calc(var(--big) * 0.893);
  color: var(--accent);
  text-shadow: 0 0 80px rgba(235, 196, 122, 0.22);
}
[data-theme="B"] .scanning .big .n,
[data-theme="B"] .home.scanning .big .n {
  color: var(--ink3);
  text-shadow: none;
}
[data-theme="B"] .big .u {
  color: #c99b4a;
  font-weight: 300;
  font-size: 44px;
}
[data-theme="B"] .hero::before {
  content: "";
  position: absolute;
  left: -200px;
  top: 80px;
  width: 1000px;
  height: 700px;
  background: radial-gradient(closest-side, rgba(235, 196, 122, 0.07), transparent);
  pointer-events: none;
}

/* ── 盘名下拉（阶段 J §3.6） ── */
.drv-wrap {
  position: relative;
}
.drv {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  margin-left: -8px;
  padding: 2px 6px 2px 8px;
  border-radius: var(--r);
  border: var(--bw) solid transparent;
  transition: background-color var(--dur-1) var(--ease);
}
.drv:hover,
.drv.open {
  background: var(--hover);
}
.drv .chev {
  width: 16px;
  height: 16px;
  color: var(--ink3);
  transition: transform var(--dur-2) var(--ease);
}
.drv.open .chev {
  transform: rotate(180deg);
}
[data-theme="C"] .drv {
  border-color: #141412;
  border-radius: 999px;
  padding: 0 8px 0 12px;
  margin-left: 0;
  background: #fff;
  box-shadow: 2px 2px 0 #141412;
}
[data-theme="C"] .drv:hover,
[data-theme="C"] .drv.open {
  background: var(--accent);
}
[data-theme="C"] .drv .chev {
  color: #141412;
}
.drv-menu {
  position: absolute;
  left: -8px;
  top: calc(100% + 8px);
  z-index: 30;
  min-width: 196px;
  padding: 6px;
  background: var(--surface);
  border-radius: var(--r-lg);
  box-shadow: var(--shadow-pop);
  display: flex;
  flex-direction: column;
  animation: menu-in var(--dur-2) var(--ease);
}
@keyframes menu-in {
  from {
    opacity: 0;
    transform: translateY(-4px);
  }
}
[data-theme="C"] .drv-menu {
  left: 0;
  border: 2px solid #141412;
  box-shadow: 4px 4px 0 #141412;
}
.drv-row {
  display: flex;
  align-items: center;
  gap: 12px;
  height: 40px;
  padding: 0 12px;
  border-radius: var(--r);
  font-size: var(--fs-body);
}
.drv-row b {
  font-weight: var(--w-semi);
  color: var(--ink);
}
.drv-row span {
  font-size: var(--fs-meta);
  color: var(--ink3);
}
.drv-row .ok {
  margin-left: auto;
  width: 16px;
  height: 16px;
  color: var(--ink2);
}
.drv-row:hover {
  background: var(--hover);
}
[data-theme="C"] .drv-row:hover {
  background: var(--accent);
}
[data-theme="C"] .drv-row b {
  font-family: var(--heading);
  font-weight: 700;
}

/* ───────── 窄窗口 / 竖屏（阶段 J §3.7）：大数字在上，容量柱横放在下面，整页上下排 ───────── */
@media (max-width: 1099px), (max-aspect-ratio: 1/1) {
  .home {
    --big: min(250px, 29vw, 22vh);
    display: flex;
    flex-direction: column;
    gap: 28px;
    padding: calc(var(--titlebar) + 12px) var(--gutter) 22px;
    overflow-x: hidden;
    overflow-y: auto;
    scrollbar-width: thin;
  }
  .hero {
    position: relative;
    left: auto;
    top: auto;
    bottom: auto;
    width: auto;
    /* 按内容定高（不再撑满剩余高度：竖屏 864×1400 时会拉成 1200 px 的空卡片）；
       多出来的高度由 margin-top:auto（这里和 .foot）分到上下两头：大数字 + 容量柱这一组在页中间，脚注贴底 */
    flex: none;
    min-height: clamp(260px, 36vh, 520px);
    margin-top: auto;
    display: flex;
    align-items: center;
    padding: 8px 0;
  }
  .hero-in {
    position: relative;
    left: auto;
    top: auto;
    z-index: 1;
    min-width: 0;
  }
  .big {
    margin-top: 16px;
  }
  .split {
    margin-top: 26px;
    flex-wrap: wrap;
    row-gap: 6px;
  }
  .actions {
    margin-top: 34px;
    gap: 28px;
  }
  .disk {
    position: relative;
    left: auto;
    right: auto;
    top: auto;
    bottom: auto;
    flex: none;
  }
  .disk-read .a {
    font-size: 60px;
  }
  .disk-read .b {
    font-size: 22px;
  }
  .colwrap {
    flex: none;
    min-height: 0;
    margin-top: 6px;
  }
  .foot {
    position: relative;
    left: auto;
    bottom: auto;
    flex: none;
    margin-top: auto;
  }
  .themes {
    margin-left: auto;
  }
  [data-theme="C"] .panel {
    display: none;
  }
  /* C：大色块就是 hero 自己 */
  [data-theme="C"] .hero {
    padding: 36px 40px;
    background: var(--accent);
    border: 2px solid #141412;
    border-radius: 28px;
    box-shadow: 6px 6px 0 #141412;
    margin-right: 6px;
  }
  [data-theme="C"] .hero::after {
    content: "";
    position: absolute;
    inset: 0;
    border-radius: 26px;
    opacity: 0.5;
    pointer-events: none;
    background: radial-gradient(rgba(20, 20, 18, 0.18) 1px, transparent 1.3px) 0 0 / 16px 16px;
  }
  [data-theme="C"] .deco {
    left: auto;
    right: -24px;
    top: -34px;
    width: 160px;
    height: 72px;
  }
  [data-theme="C"] .foot {
    color: var(--ink3);
  }
  [data-theme="B"] .hero::before {
    left: -120px;
    top: -40px;
    width: 760px;
    height: 520px;
  }
  /* D 山脊：左栏内容在上，山脊线在下面占满剩余高度（左右铺到窗口边），脚注贴底 */
  .home.rg {
    --rg-pad: var(--gutter);
    gap: 18px;
    overflow-y: hidden;
  }
  .rg-left {
    order: 1;
    position: relative;
    top: auto;
    bottom: auto;
    width: auto;
    padding: 0;
    flex: none;
    margin-top: 4px;
  }
  .rg-view {
    order: 2;
    flex: 1;
    min-height: 240px;
    margin: 0 calc(-1 * var(--gutter));
  }
  .home.rg .foot {
    order: 3;
    margin-top: 0;
  }
  .rg-metric {
    margin-top: 18px;
  }
  .rg-num .num {
    font-size: 60px;
  }
  .rg-actions {
    margin-top: 18px;
  }
  .rg-legend {
    position: static;
    flex-direction: row;
    flex-wrap: wrap;
    gap: 6px 22px;
    margin-top: 18px;
    font-size: 12px;
  }
}
/* 窄、高度中等（1000×800 这类）：间距收一点，整页不出滚动条 */
@media (max-width: 1099px) and (max-height: 879px), (max-aspect-ratio: 1/1) and (max-height: 879px) {
  .home {
    gap: 20px;
    padding-bottom: 16px;
  }
  .actions {
    margin-top: 26px;
  }
  [data-theme="C"] .hero {
    padding: 26px 40px;
  }
}
/* D 山脊、窄而且不高：图例让位给山脊线 */
@media (max-width: 1099px) and (max-height: 819px), (max-aspect-ratio: 1/1) and (max-height: 819px) {
  .rg-legend {
    display: none;
  }
}
/* 窄而且矮（720×640 这类）：收紧上下间距，插画让位 */
@media (max-width: 1099px) and (max-height: 759px), (max-aspect-ratio: 1/1) and (max-height: 759px) {
  .home {
    gap: 18px;
    padding-bottom: 14px;
  }
  .big {
    margin-top: 10px;
  }
  .split {
    margin-top: 16px;
  }
  .actions {
    margin-top: 20px;
  }
  .disk-read .a {
    font-size: 46px;
  }
  [data-theme="C"] .hero {
    padding: 22px 32px;
  }
  [data-theme="C"] .deco {
    display: none;
  }
  /* 盘名、读数、已用并成一行 */
  .disk {
    display: grid;
    grid-template-columns: auto 1fr auto;
    align-items: center;
    column-gap: 18px;
  }
  .disk-h {
    display: contents;
  }
  .disk-h .pct {
    order: 3;
  }
  .disk-read {
    order: 2;
    margin-top: 0;
  }
  .colwrap {
    order: 4;
    grid-column: 1 / -1;
    --hbar: 50px;
  }
  .disk-read .a {
    font-size: 40px;
  }
  .disk-read .b {
    font-size: 18px;
  }
}
</style>
