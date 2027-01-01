<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref } from 'vue';
import { Head, Link } from '@inertiajs/vue3';

withDefaults(
  defineProps<{
    title?: string;
    message?: string;
  }>(),
  {
    title: 'Syathir',
    message: 'Precision in Motion',
  }
);

// Standing vintage brass floor lamp state (starts OFF in darkness until pull-chain is tugged)
const isLit = ref(false);
const pullOffset = ref(0);
const isDraggingCord = ref(false);
const cordStartY = ref(0);
const draggedEnough = ref(false);
const cordSwing = ref(false);

// 3D Astrolabe cursor tilt & pulse (now floating freely in space without a box!)
const tiltX = ref(0);
const tiltY = ref(0);
const hoveringAstro = ref(false);
const pulseKey = ref(0);

// Real-time astronomical clock (Jakarta default; click readout to preview other cities/sunset)
const cities = [
  { name: 'Jakarta', tz: 'Asia/Jakarta', label: 'WIB', qibla: '295.1° WNW', qiblaDeg: 295.1 },
  { name: 'Los Angeles', tz: 'America/Los_Angeles', label: 'PST', qibla: '23.4° NNE', qiblaDeg: 23.4 },
  { name: 'Makkah', tz: 'Asia/Riyadh', label: 'AST', qibla: '21.4°N · 39.8°E', qiblaDeg: 0 },
  { name: 'Tokyo', tz: 'Asia/Tokyo', label: 'JST', qibla: '293.0° WNW', qiblaDeg: 293.0 },
];
const cityIdx = ref(0);
const activeCity = computed(() => cities[cityIdx.value]);

function cycleCity() {
  cityIdx.value = (cityIdx.value + 1) % cities.length;
}

const now = ref(new Date());
let clockTimer: ReturnType<typeof setInterval> | undefined;
let copyTimer: ReturnType<typeof setTimeout> | undefined;
let cordTimer: ReturnType<typeof setTimeout> | undefined;
let swingRaf: number | undefined;

const cityTime = computed(() => {
  const fmt = new Intl.DateTimeFormat('en-GB', {
    timeZone: activeCity.value.tz,
    hour: '2-digit',
    minute: '2-digit',
    second: '2-digit',
    hour12: false,
  });
  const parts = fmt.formatToParts(now.value);
  const get = (t: string) => Number(parts.find((p) => p.type === t)?.value ?? 0);
  const h = get('hour');
  const m = get('minute');
  const s = get('second');
  return {
    decimalHour: h + m / 60 + s / 3600,
    formatted: `${String(h).padStart(2, '0')}:${String(m).padStart(2, '0')}:${String(s).padStart(2, '0')}`,
  };
});

// Real-time Sun hugging Earth's curved horizon rim
const earthSolar = computed(() => {
  const t = cityTime.value.decimalHour;
  const sunrise = 5.65;
  const sunset = 18.08;
  const twilightMargin = 0.55;
  const isDay = t >= sunrise && t <= sunset;
  const isTwilight = !isDay && t >= sunrise - twilightMargin && t <= sunset + twilightMargin;

  const rawProgress = (t - sunrise) / (sunset - sunrise);
  const clamped = Math.max(0, Math.min(1, rawProgress));
  const sunX = 18 + clamped * 64;

  const dxFromCenter = (sunX - 50) / 50;
  const earthCurveDrop = dxFromCenter * dxFromCenter * 92;
  const sinArc = isDay ? Math.sin(clamped * Math.PI) : 0;

  const sunBottomPx = isDay
    ? 142 - earthCurveDrop + sinArc * 26
    : isTwilight
      ? 118 - earthCurveDrop
      : 60 - earthCurveDrop;

  const sunOpacity = isDay ? Math.min(1, 0.5 + sinArc * 0.5) : isTwilight ? 0.55 : 0;
  const isSunsetWarm = (t >= 16.5 && t <= 18.6) || (t >= 5.2 && t <= 6.8);
  const nightIntensity = isDay
    ? Math.max(0.16, 0.55 - sinArc * 0.39)
    : isTwilight
      ? 0.72
      : 1.0;

  let phase = 'ISHA';
  if (t >= 4.4 && t < 5.8) phase = 'FAJR';
  else if (t >= 5.8 && t < 11.7) phase = 'SHURUQ';
  else if (t >= 11.7 && t < 15.1) phase = 'DHUHR';
  else if (t >= 15.1 && t < 17.5) phase = 'ASR';
  else if (t >= 17.5 && t < 19.0) phase = 'MAGHRIB';

  return {
    isDay,
    isTwilight,
    isSunsetWarm,
    nightIntensity,
    phase,
    sunX,
    sunBottomPx,
    sunOpacity,
    cityLightOpacity: isDay ? 0.22 + (1 - sinArc) * 0.55 : 0.96,
  };
});

// Deterministic deep-space starfield (165 micro-stars with spectral colors & magnitudes)
const starPalette = ['#ffffff', '#dbeafe', '#fef3c7', '#fde68a', '#e0f2fe', '#fed7aa'];
const deepStars = Array.from({ length: 165 }, (_, i) => {
  const s1 = Math.sin(i * 12.9898 + 78.233) * 43758.5453;
  const s2 = Math.sin(i * 93.989 + 67.345) * 28461.123;
  const s3 = Math.sin(i * 45.164 + 19.872) * 19532.874;
  const r1 = s1 - Math.floor(s1);
  const r2 = s2 - Math.floor(s2);
  const r3 = s3 - Math.floor(s3);
  const isBright = r3 > 0.91;
  const isMedium = r3 > 0.58 && !isBright;
  return {
    x: Number((r1 * 98 + 1).toFixed(2)),
    y: Number((r2 * 76 + 1).toFixed(2)),
    size: isBright ? 2.1 + (r3 - 0.91) * 7 : isMedium ? 1.15 + r3 * 0.5 : 0.65 + r3 * 0.45,
    opacity: isBright ? 0.95 : isMedium ? 0.62 : 0.36,
    color: starPalette[i % starPalette.length],
    twinkle: isBright || i % 3 === 0,
    flare: isBright && i % 2 === 0,
    delay: Number(((i * 0.37) % 5.2).toFixed(2)),
    duration: Number((2.6 + (r3 * 3.2)).toFixed(2)),
  };
});

// Copyable CLI quick-commands
const cliCommands = ['syathir schema generate', 'syathir check', 'syathir docs'];
const copiedCmd = ref<string | null>(null);

function copyCommand(cmd: string) {
  if (typeof navigator !== 'undefined' && navigator.clipboard) {
    navigator.clipboard.writeText(cmd).catch(() => {});
  }
  copiedCmd.value = cmd;
  if (copyTimer) clearTimeout(copyTimer);
  copyTimer = setTimeout(() => {
    if (copiedCmd.value === cmd) copiedCmd.value = null;
  }, 1500);
}

// 15 alternating 3D fabric pleats with subtle perspective curve for the vintage lampshade
const shadePleats = Array.from({ length: 15 }, (_, i) => {
  const t0 = i / 15;
  const t1 = (i + 1) / 15;
  const topX0 = 34 + t0 * 72;
  const topX1 = 34 + t1 * 72;
  const botX0 = 12 + t0 * 116;
  const botX1 = 12 + t1 * 116;
  const distFromCenter = Math.abs((t0 + t1) / 2 - 0.5) * 2;
  return {
    points: `${topX0.toFixed(1)},27 ${topX1.toFixed(1)},27 ${botX1.toFixed(1)},113 ${botX0.toFixed(1)},113`,
    isLight: i % 2 === 0,
    centerGlow: Math.max(0, 1 - distFromCenter * 1.1),
  };
});

// Dynamic brass beads along the pull-chain (stretches naturally as pullOffset grows)
const chainBeads = computed(() => {
  const totalLen = 40 + pullOffset.value;
  const count = Math.max(8, Math.round(totalLen / 4.6));
  return Array.from({ length: count }, (_, idx) => ({
    cy: 4 + (idx * (totalLen - 6)) / Math.max(1, count - 1),
  }));
});

const solarAngleDeg = computed(() => ((cityTime.value.decimalHour - 6) / 24) * 360);

// Full-sky famous constellations (free across the cosmic background, no box!)
const starfield = [
  // 0..6: Orion (upper-left sky)
  { x: 6, y: 16, s: 2.2, d: 0.0, sparkle: true },
  { x: 13, y: 18, s: 1.7, d: 0.7, sparkle: false },
  { x: 8.2, y: 26, s: 1.6, d: 1.2, sparkle: false },
  { x: 9.7, y: 25.2, s: 1.8, d: 0.4, sparkle: false },
  { x: 11.2, y: 24.4, s: 1.6, d: 1.8, sparkle: false },
  { x: 6.4, y: 36, s: 1.5, d: 2.2, sparkle: false },
  { x: 13.5, y: 34, s: 2.3, d: 0.9, sparkle: true },
  // 7..13: Ursa Major / Big Dipper (upper-center-right sky)
  { x: 46, y: 11, s: 1.7, d: 1.1, sparkle: false },
  { x: 51, y: 13.5, s: 1.8, d: 0.3, sparkle: false },
  { x: 55.5, y: 15, s: 1.8, d: 1.7, sparkle: false },
  { x: 60, y: 16.5, s: 1.5, d: 2.4, sparkle: false },
  { x: 61.5, y: 23, s: 1.6, d: 0.6, sparkle: false },
  { x: 67.5, y: 22, s: 1.8, d: 1.5, sparkle: false },
  { x: 67, y: 14, s: 2.2, d: 2.0, sparkle: true },
  // 14..18: Cassiopeia "W" (mid-left sky)
  { x: 24, y: 12, s: 1.7, d: 0.5, sparkle: false },
  { x: 27, y: 18, s: 2.1, d: 1.4, sparkle: true },
  { x: 30.5, y: 14.5, s: 1.8, d: 2.1, sparkle: false },
  { x: 33.5, y: 20, s: 1.6, d: 0.8, sparkle: false },
  { x: 37.5, y: 15.5, s: 1.5, d: 1.9, sparkle: false },
  // 19..25: Scorpius hook (lower-right sky above Earth)
  { x: 74, y: 54, s: 1.5, d: 1.3, sparkle: false },
  { x: 77, y: 59, s: 2.2, d: 0.2, sparkle: true },
  { x: 78.5, y: 65, s: 1.5, d: 2.5, sparkle: false },
  { x: 81.5, y: 70, s: 1.5, d: 1.0, sparkle: false },
  { x: 85, y: 69.5, s: 1.6, d: 1.8, sparkle: false },
  { x: 86.5, y: 64.5, s: 1.9, d: 0.6, sparkle: false },
  { x: 84.5, y: 62, s: 1.4, d: 2.3, sparkle: false },
];

const constellationLines: Array<[number, number]> = [
  [0, 1], [0, 2], [1, 4], [2, 3], [3, 4], [2, 5], [4, 6], [5, 6],
  [7, 8], [8, 9], [9, 10], [10, 11], [11, 12], [12, 13], [13, 10],
  [14, 15], [15, 16], [16, 17], [17, 18],
  [19, 20], [20, 21], [21, 22], [22, 23], [23, 24], [24, 25],
];

const cityLights = [
  // Organic satellite city-light clusters across the Earth limb
  { x: 21, y: 45, r: 1.5, a: 0.7 }, { x: 22.4, y: 44.2, r: 2.3, a: 0.9 }, { x: 23.8, y: 46, r: 1.2, a: 0.65 },
  { x: 28, y: 39, r: 1.6, a: 0.75 }, { x: 29.4, y: 37.8, r: 2.6, a: 0.95 }, { x: 30.8, y: 39.2, r: 1.4, a: 0.7 }, { x: 32.1, y: 38.4, r: 1.9, a: 0.8 },
  { x: 36.8, y: 34.5, r: 1.5, a: 0.75 }, { x: 38.2, y: 33.2, r: 2.8, a: 1.0 }, { x: 39.7, y: 33.9, r: 1.8, a: 0.85 }, { x: 41.2, y: 32.5, r: 1.3, a: 0.7 },
  { x: 44.8, y: 29.8, r: 2.1, a: 0.85 }, { x: 46.2, y: 28.6, r: 3.0, a: 1.0 }, { x: 47.7, y: 30.1, r: 1.7, a: 0.8 }, { x: 49.4, y: 31.8, r: 1.4, a: 0.7 },
  { x: 52.3, y: 28.4, r: 2.7, a: 0.95 }, { x: 53.8, y: 27.6, r: 1.8, a: 0.85 }, { x: 55.4, y: 29.5, r: 2.2, a: 0.9 }, { x: 57.1, y: 30.8, r: 1.5, a: 0.75 },
  { x: 60.4, y: 32.6, r: 2.4, a: 0.9 }, { x: 61.9, y: 33.8, r: 1.6, a: 0.75 }, { x: 64.8, y: 35.2, r: 1.9, a: 0.8 },
  { x: 68.2, y: 37.9, r: 2.3, a: 0.9 }, { x: 69.8, y: 39.1, r: 1.4, a: 0.7 }, { x: 73.5, y: 42.4, r: 1.8, a: 0.8 }, { x: 75.2, y: 44.1, r: 1.2, a: 0.65 },
  { x: 35.5, y: 48.2, r: 1.4, a: 0.6 }, { x: 43.6, y: 45.8, r: 1.7, a: 0.7 }, { x: 45.1, y: 46.9, r: 1.2, a: 0.6 },
  { x: 54.4, y: 44.8, r: 1.9, a: 0.75 }, { x: 56.0, y: 46.2, r: 1.3, a: 0.6 }, { x: 62.6, y: 47.6, r: 1.5, a: 0.65 },
];

const syathirFavicon =
  'data:image/svg+xml,' +
  encodeURIComponent(
    '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64"><rect width="64" height="64" rx="16" fill="#07090F"/><circle cx="32" cy="32" r="24" fill="none" stroke="#F59E0B" stroke-width="2" opacity="0.55"/><rect x="19" y="19" width="26" height="26" rx="2" fill="none" stroke="#FDE68A" stroke-width="2.6"/><rect x="19" y="19" width="26" height="26" rx="2" transform="rotate(45 32 32)" fill="none" stroke="#F59E0B" stroke-width="2.6"/><circle cx="32" cy="32" r="4.5" fill="#FEF3C7"/></svg>'
  );

const degreeTicks = Array.from({ length: 72 }, (_, i) => i * 5);
const zodiacAngles = Array.from({ length: 12 }, (_, i) => i * 30);

onMounted(() => {
  clockTimer = setInterval(() => {
    now.value = new Date();
  }, 1000);
});

onUnmounted(() => {
  if (clockTimer) clearInterval(clockTimer);
  if (copyTimer) clearTimeout(copyTimer);
  if (cordTimer) clearTimeout(cordTimer);
  if (swingRaf !== undefined) cancelAnimationFrame(swingRaf);
});

function triggerLampToggle() {
  isLit.value = !isLit.value;
  cordSwing.value = false;
  if (swingRaf !== undefined) cancelAnimationFrame(swingRaf);
  swingRaf = requestAnimationFrame(() => {
    cordSwing.value = true;
  });
}

function onCordPointerDown(e: PointerEvent) {
  const target = e.currentTarget as HTMLElement;
  target.setPointerCapture(e.pointerId);
  isDraggingCord.value = true;
  cordSwing.value = false;
  cordStartY.value = e.clientY;
  draggedEnough.value = false;
}

function onCordPointerMove(e: PointerEvent) {
  if (!isDraggingCord.value) return;
  const delta = Math.max(0, Math.min(44, e.clientY - cordStartY.value));
  pullOffset.value = delta;
  if (delta >= 20) draggedEnough.value = true;
}

function onCordPointerUp() {
  if (!isDraggingCord.value) return;
  isDraggingCord.value = false;
  if (draggedEnough.value || pullOffset.value < 6) {
    if (pullOffset.value < 6) {
      pullOffset.value = 28;
      if (cordTimer) clearTimeout(cordTimer);
      cordTimer = setTimeout(() => {
        triggerLampToggle();
        pullOffset.value = 0;
      }, 130);
      return;
    }
    triggerLampToggle();
  }
  pullOffset.value = 0;
}

function onCordKeydown(e: KeyboardEvent) {
  if (e.key === 'Enter' || e.key === ' ') {
    e.preventDefault();
    pullOffset.value = 28;
    if (cordTimer) clearTimeout(cordTimer);
    cordTimer = setTimeout(() => {
      triggerLampToggle();
      pullOffset.value = 0;
    }, 130);
  }
}

function onAstroMove(e: MouseEvent) {
  const el = e.currentTarget as HTMLElement;
  const rect = el.getBoundingClientRect();
  const px = (e.clientX - rect.left) / rect.width;
  const py = (e.clientY - rect.top) / rect.height;
  tiltY.value = (px - 0.5) * 30;
  tiltX.value = (0.5 - py) * 30;
  hoveringAstro.value = true;
}

function onAstroLeave() {
  hoveringAstro.value = false;
  tiltX.value = 0;
  tiltY.value = 0;
}

function pulseAstrolabe() {
  pulseKey.value += 1;
}
</script>

<template>
  <Head :title="title">
    <link rel="icon" type="image/svg+xml" :href="syathirFavicon" />
  </Head>

  <div
    class="relative min-h-dvh overflow-x-hidden bg-[#040509] text-zinc-100 antialiased selection:bg-amber-400/25 selection:text-amber-200 lg:h-dvh lg:overflow-hidden"
  >
    <!-- WARM FLOOR-LAMP LIGHT CONE BLOOM (originates from the standing vintage lamp on the right!) -->
    <div
      class="pointer-events-none fixed bottom-0 right-0 z-20 transition-all duration-[1800ms] ease-out"
      :class="isLit ? 'h-[95vh] w-[90vw] opacity-40' : 'h-24 w-24 opacity-0'"
      style="
        background: radial-gradient(
          ellipse 65% 70% at 92% 48%,
          rgba(251, 191, 36, 0.36),
          rgba(234, 88, 12, 0.12) 45%,
          transparent 76%
        );
      "
    />

    <!-- RADIAL LAMP-FLOOD REVEAL LAYER (slow, silky expansion from the standing lamp shade!) -->
    <div
      class="lamp-reveal-layer relative min-h-dvh lg:h-dvh"
      :class="isLit ? 'lamp-revealed pointer-events-auto' : 'lamp-hidden pointer-events-none'"
      :inert="!isLit"
      :aria-hidden="!isLit"
    >
      <!-- COSMIC EARTH HORIZON + DEEP-SPACE STARFIELD + FULL-SKY CONSTELLATIONS (no box!) -->
      <div class="pointer-events-none absolute inset-0 overflow-hidden">
        <div
          class="absolute inset-0 transition-all duration-[1600ms]"
          :style="{
            background: earthSolar.isDay
              ? 'radial-gradient(ellipse at top, #0d162c 0%, #05070e 68%)'
              : 'radial-gradient(ellipse at top, #070b18 0%, #020307 72%)',
          }"
        />

        <!-- Faint Milky Way Nebula Band (emerges at night / twilight) -->
        <div
          class="absolute -inset-x-24 -top-24 h-[78vh] -rotate-12 blur-3xl transition-opacity duration-[1800ms]"
          :style="{
            opacity: earthSolar.nightIntensity * 0.42,
            background:
              'radial-gradient(ellipse 68% 18% at 48% 36%, rgba(147,197,253,0.18), rgba(196,181,253,0.09) 42%, rgba(251,191,36,0.05) 65%, transparent 85%)',
          }"
        />

        <!-- Multi-layer Deep-Space Starfield (165 micro-stars; dramatically richer at night!) -->
        <div
          class="absolute inset-0 transition-all duration-[1500ms] ease-out"
          :style="{
            opacity: earthSolar.nightIntensity,
            transform: `translate3d(${-tiltY * 0.18}px, ${tiltX * 0.18}px, 0)`,
          }"
        >
          <template v-for="(s, idx) in deepStars" :key="`ds-${idx}`">
            <svg
              v-if="s.flare"
              class="star-twinkle absolute -translate-x-1/2 -translate-y-1/2"
              :style="{
                left: `${s.x}%`,
                top: `${s.y}%`,
                width: `${s.size * 3.8}px`,
                height: `${s.size * 3.8}px`,
                color: s.color,
                animationDelay: `${s.delay}s`,
                animationDuration: `${s.duration}s`,
              }"
              viewBox="0 0 16 16"
              fill="currentColor"
              aria-hidden="true"
            >
              <path d="M8 0 L9 7 L16 8 L9 9 L8 16 L7 9 L0 8 L7 7 Z" />
            </svg>
            <span
              v-else
              class="absolute -translate-x-1/2 -translate-y-1/2 rounded-full"
              :class="s.twinkle ? 'star-twinkle' : ''"
              :style="{
                left: `${s.x}%`,
                top: `${s.y}%`,
                width: `${s.size}px`,
                height: `${s.size}px`,
                backgroundColor: s.color,
                opacity: s.opacity,
                boxShadow: s.size > 1.5 ? `0 0 ${Math.round(s.size * 3)}px ${s.color}` : 'none',
                animationDelay: `${s.delay}s`,
                animationDuration: `${s.duration}s`,
              }"
            />
          </template>

          <!-- Subtle Shooting Stars (visible during night & deep twilight) -->
          <template v-if="earthSolar.nightIntensity >= 0.65">
            <div class="shooting-star shooting-star-1" />
            <div class="shooting-star shooting-star-2" />
          </template>
        </div>

        <!-- Full-sky parallax constellations (Orion, Ursa Major, Cassiopeia, Scorpius) -->
        <div
          class="absolute inset-0 transition-all duration-500 ease-out"
          :style="{
            opacity: 0.45 + earthSolar.nightIntensity * 0.55,
            transform: `translate3d(${-tiltY * 0.4}px, ${tiltX * 0.4}px, 0)`,
          }"
        >
          <svg
            class="h-full w-full"
            viewBox="0 0 100 100"
            preserveAspectRatio="none"
            fill="none"
            aria-hidden="true"
          >
            <g stroke="rgba(251,191,36,0.16)" stroke-width="0.12">
              <line
                v-for="([a, b], idx) in constellationLines"
                :key="`cl-${idx}`"
                :x1="starfield[a].x"
                :y1="starfield[a].y"
                :x2="starfield[b].x"
                :y2="starfield[b].y"
              />
            </g>
          </svg>
          <template v-for="(star, idx) in starfield" :key="idx">
            <svg
              v-if="star.sparkle"
              class="star-twinkle absolute -translate-x-1/2 -translate-y-1/2 text-amber-200 drop-shadow-[0_0_5px_rgba(253,230,138,0.9)]"
              :style="{
                left: `${star.x}%`,
                top: `${star.y}%`,
                width: `${star.s * 4.2}px`,
                height: `${star.s * 4.2}px`,
                animationDelay: `${star.d}s`,
              }"
              viewBox="0 0 16 16"
              fill="currentColor"
              aria-hidden="true"
            >
              <path d="M8 0 L9.4 6.6 L16 8 L9.4 9.4 L8 16 L6.6 9.4 L0 8 L6.6 6.6 Z" />
            </svg>
            <span
              v-else
              class="star-twinkle absolute -translate-x-1/2 -translate-y-1/2 rounded-full bg-amber-100/85 shadow-[0_0_6px_rgba(253,230,138,0.8)]"
              :style="{
                left: `${star.x}%`,
                top: `${star.y}%`,
                width: `${star.s}px`,
                height: `${star.s}px`,
                animationDelay: `${star.d}s`,
              }"
            />
          </template>
        </div>

        <!-- Real-Time Sun hugging Earth's curved rim (rendered BEHIND Earth limb) -->
        <div
          class="absolute inset-0 transition-opacity duration-[1600ms]"
          :style="{ opacity: earthSolar.sunOpacity }"
        >
          <div
            class="absolute -translate-x-1/2 rounded-full blur-3xl transition-all duration-[1400ms] ease-out"
            :style="{
              left: `${earthSolar.sunX}%`,
              bottom: `${earthSolar.sunBottomPx - 58}px`,
              width: '580px',
              height: '230px',
              background: earthSolar.isSunsetWarm
                ? 'radial-gradient(ellipse, rgba(249,115,22,0.58) 0%, rgba(194,65,12,0.28) 45%, transparent 75%)'
                : 'radial-gradient(ellipse, rgba(251,191,36,0.48) 0%, rgba(234,88,12,0.20) 45%, transparent 74%)',
            }"
          />
          <!-- Feathered Multi-Layer Solar Corona (no hard flat disc!) -->
          <div
            class="absolute -translate-x-1/2 transition-all duration-[1400ms] ease-out"
            :style="{
              left: `${earthSolar.sunX}%`,
              bottom: `${earthSolar.sunBottomPx}px`,
            }"
          >
            <!-- Outer atmospheric halo -->
            <div
              class="absolute left-1/2 top-1/2 h-36 w-36 -translate-x-1/2 -translate-y-1/2 rounded-full blur-2xl"
              :style="{
                background: earthSolar.isSunsetWarm
                  ? 'radial-gradient(circle, rgba(251,146,60,0.72) 0%, rgba(234,88,12,0.28) 45%, transparent 72%)'
                  : 'radial-gradient(circle, rgba(254,240,138,0.68) 0%, rgba(251,191,36,0.26) 45%, transparent 72%)',
              }"
            />
            <!-- Soft feathered solar core -->
            <div
              class="relative h-14 w-14 rounded-full blur-[1.5px]"
              :style="{
                background: earthSolar.isSunsetWarm
                  ? 'radial-gradient(circle, #ffffff 0%, #ffedd5 28%, rgba(251,146,60,0.78) 56%, transparent 74%)'
                  : 'radial-gradient(circle, #ffffff 0%, #fef9c3 30%, rgba(251,191,36,0.72) 56%, transparent 74%)',
              }"
            />
            <!-- Subtle anamorphic horizon flare -->
            <div
              class="absolute left-1/2 top-1/2 h-[1.5px] w-72 -translate-x-1/2 -translate-y-1/2 bg-gradient-to-r from-transparent via-amber-100/80 to-transparent blur-[0.6px]"
            />
            <div
              class="absolute left-1/2 top-1/2 h-16 w-[1.5px] -translate-x-1/2 -translate-y-1/2 bg-gradient-to-b from-transparent via-amber-100/45 to-transparent blur-[0.8px]"
            />
          </div>
        </div>

        <!-- Curved Half-Earth Horizon rising from bottom -->
        <div class="earth-horizon-wrap absolute inset-x-0 bottom-0 h-[18vh] min-h-[120px] sm:h-[24vh] sm:min-h-[165px]">
          <div
            class="earth-globe relative left-1/2 top-6 mx-auto h-[1400px] w-[1400px] -translate-x-1/2 overflow-hidden rounded-full transition-shadow duration-1000 sm:top-8 sm:h-[1800px] sm:w-[1800px]"
            :style="{
              boxShadow: earthSolar.isDay
                ? '0 -6px 38px 4px rgba(96, 165, 250, 0.55), 0 -22px 95px 12px rgba(251, 191, 36, 0.25), inset 0 18px 50px rgba(147, 197, 253, 0.42)'
                : '0 -5px 32px 2px rgba(59, 130, 246, 0.40), 0 -18px 75px 6px rgba(30, 58, 138, 0.35), inset 0 14px 40px rgba(96, 165, 250, 0.28)',
            }"
          >
            <!-- Translucent orbital cloud wisps & subtle landmass curvature -->
            <div
              class="pointer-events-none absolute left-1/2 top-2 h-40 w-[1080px] -translate-x-1/2 rounded-full blur-2xl"
              style="
                background:
                  radial-gradient(ellipse 24% 40% at 32% 35%, rgba(191, 219, 254, 0.14), transparent 72%),
                  radial-gradient(ellipse 28% 36% at 64% 30%, rgba(147, 197, 253, 0.13), transparent 70%),
                  radial-gradient(ellipse 18% 30% at 48% 58%, rgba(253, 224, 71, 0.08), transparent 70%);
              "
            />
            <div
              class="relative mx-auto mt-10 h-44 w-[960px] transition-opacity duration-1000"
              :style="{ opacity: earthSolar.cityLightOpacity }"
            >
              <span
                v-for="(city, ci) in cityLights"
                :key="`city-${ci}`"
                class="absolute rounded-full bg-amber-300 shadow-[0_0_8px_2px_rgba(251,191,36,0.75)]"
                :style="{
                  left: `${city.x}%`,
                  top: `${city.y}%`,
                  width: `${city.r}px`,
                  height: `${city.r}px`,
                  opacity: city.a,
                }"
              />
            </div>
          </div>
        </div>

        <div class="absolute inset-0 bg-gradient-to-b from-[#040509]/50 via-transparent to-[#040509]/35" />
      </div>

      <!-- MAIN CONTENT (zero desktop scrollbar on 720p/768p/1080p, clean scroll on mobile without colliding with the lamp) -->
      <div class="relative z-10 mx-auto flex min-h-dvh max-w-6xl flex-col px-5 py-4 pb-36 sm:px-6 sm:py-5 sm:pb-8 sm:pr-28 lg:h-dvh lg:px-10 lg:py-5 lg:pb-5 lg:pr-32">
        <!-- Clean Framework Header (no Dashboard button) -->
        <header class="flex items-center justify-between">
          <div class="flex items-center gap-3">
            <div
              class="flex h-9 w-9 items-center justify-center rounded-xl border border-amber-400/25 bg-amber-500/10 text-amber-300 shadow-[0_0_24px_-6px_rgba(245,158,11,0.45)] backdrop-blur-sm"
            >
              <svg class="h-5 w-5" viewBox="0 0 32 32" fill="none" aria-hidden="true">
                <circle cx="16" cy="16" r="13" stroke="currentColor" stroke-width="1.3" opacity="0.45" />
                <rect x="9" y="9" width="14" height="14" rx="1" stroke="currentColor" stroke-width="1.6" />
                <rect
                  x="9"
                  y="9"
                  width="14"
                  height="14"
                  rx="1"
                  transform="rotate(45 16 16)"
                  stroke="currentColor"
                  stroke-width="1.6"
                />
                <circle cx="16" cy="16" r="2.2" fill="currentColor" />
              </svg>
            </div>
            <span class="text-base font-semibold tracking-tight text-white">Syathir</span>
          </div>

          <nav class="flex items-center gap-2.5 text-sm">
            <a
              href="https://github.com/HarryFtrh/syathir/tree/master/docs"
              target="_blank"
              rel="noopener noreferrer"
              class="nav-pill rounded-full px-4 py-2 font-medium text-zinc-300/90 transition-all duration-300 ease-out hover:bg-white/[0.06] hover:text-amber-100 focus:outline-none focus-visible:ring-1 focus-visible:ring-amber-300/60"
            >
              Docs
            </a>
            <Link
              href="/login"
              class="glass-btn rounded-full border border-white/[0.14] bg-white/[0.05] px-4.5 py-2 font-medium text-zinc-100 backdrop-blur-md transition-all duration-300 ease-out hover:-translate-y-px hover:border-amber-300/35 hover:bg-white/[0.1] hover:text-amber-100 hover:shadow-[0_8px_24px_-8px_rgba(251,191,36,0.3)] focus:outline-none focus-visible:ring-1 focus-visible:ring-amber-300/60 active:translate-y-0"
            >
              Log in
            </Link>
          </nav>
        </header>

        <!-- Hero Left + Free-Floating 3D Astrolabe Right (NO BOX!) -->
        <main class="my-auto grid items-center gap-8 py-4 lg:grid-cols-12 lg:gap-6 lg:py-0">
          <section class="lg:col-span-6">
            <p class="font-mono text-xs uppercase tracking-[0.22em] text-amber-400/95">
              Rust Modular Monolith · Inertia
            </p>

            <h1
              class="mt-4 bg-gradient-to-b from-white via-zinc-100 to-amber-100/75 bg-clip-text text-4xl font-bold tracking-tight text-transparent sm:text-5xl lg:text-[3.5rem] lg:leading-[1.06]"
            >
              {{ message }}.
            </h1>

            <p class="mt-5 max-w-md text-base leading-relaxed text-zinc-300/85">
              Named after the 14th-century astronomer Ibn al-Shatir — built for strict module
              boundaries, Blueprint migrations, and fail-closed tenant isolation.
            </p>

            <div class="mt-8 flex flex-wrap items-center gap-3.5">
              <Link
                href="/login"
                class="cta-primary cta-shimmer group relative inline-flex items-center gap-2.5 overflow-hidden rounded-full bg-gradient-to-b from-amber-300 via-amber-400 to-amber-500 px-6 py-3 text-sm font-semibold text-zinc-950 transition-all duration-500 ease-[cubic-bezier(0.22,1,0.36,1)] hover:-translate-y-0.5 hover:brightness-105 focus:outline-none focus-visible:ring-2 focus-visible:ring-amber-300/70 active:translate-y-0 active:scale-[0.985]"
              >
                <span>Start Building</span>
                <span
                  class="inline-block transition-transform duration-500 ease-[cubic-bezier(0.22,1,0.36,1)] group-hover:translate-x-1"
                  aria-hidden="true"
                  >&rarr;</span
                >
              </Link>

              <a
                href="https://github.com/HarryFtrh/syathir"
                target="_blank"
                rel="noopener noreferrer"
                class="glass-btn group inline-flex items-center gap-2 rounded-full border border-white/[0.14] bg-white/[0.04] px-5.5 py-3 text-sm font-medium text-zinc-200 backdrop-blur-md transition-all duration-500 ease-[cubic-bezier(0.22,1,0.36,1)] hover:-translate-y-0.5 hover:border-amber-300/35 hover:bg-white/[0.09] hover:text-amber-50 hover:shadow-[0_12px_30px_-10px_rgba(251,191,36,0.28)] focus:outline-none focus-visible:ring-1 focus-visible:ring-amber-300/60 active:translate-y-0 active:scale-[0.985]"
              >
                <svg class="h-4 w-4 opacity-80 transition-opacity duration-300 group-hover:opacity-100" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
                  <path
                    fill-rule="evenodd"
                    clip-rule="evenodd"
                    d="M12 2C6.477 2 2 6.484 2 12.017c0 4.425 2.865 8.18 6.839 9.504.5.092.682-.217.682-.483 0-.237-.008-.868-.013-1.703-2.782.605-3.369-1.343-3.369-1.343-.454-1.158-1.11-1.466-1.11-1.466-.908-.62.069-.608.069-.608 1.003.07 1.53 1.032 1.53 1.032.892 1.53 2.341 1.088 2.91.832.092-.647.35-1.088.636-1.338-2.22-.253-4.555-1.113-4.555-4.951 0-1.093.39-1.988 1.029-2.688-.103-.253-.446-1.272.098-2.65 0 0 .84-.27 2.75 1.026A9.564 9.564 0 0112 6.844c.85.004 1.705.115 2.504.337 1.909-1.296 2.747-1.027 2.747-1.027.546 1.379.202 2.398.1 2.651.64.7 1.028 1.595 1.028 2.688 0 3.848-2.339 4.695-4.566 4.943.359.309.678.92.678 1.855 0 1.338-.012 2.419-.012 2.747 0 .268.18.58.688.482A10.019 10.019 0 0022 12.017C22 6.484 17.522 2 12 2z"
                  />
                </svg>
                <span>GitHub</span>
              </a>
            </div>

            <div class="mt-7 flex flex-wrap items-center gap-2 border-t border-white/10 pt-4 font-mono text-[11px] lg:mt-8">
              <button
                v-for="cmd in cliCommands"
                :key="cmd"
                type="button"
                class="cursor-pointer rounded-full border border-white/[0.08] bg-black/40 px-3 py-1.5 text-zinc-300/85 backdrop-blur-md transition-all duration-300 hover:border-amber-300/35 hover:bg-black/60 hover:text-amber-200 focus:outline-none focus-visible:ring-1 focus-visible:ring-amber-300/60"
                @click="copyCommand(cmd)"
              >
                <span class="mr-1.5 text-amber-400/70">$</span>{{ copiedCmd === cmd ? 'copied!' : cmd }}
              </button>
            </div>
          </section>

          <!-- Free-Floating 4-Layer 3D Planispheric Astrolabe (scales cleanly on mobile & tablet!) -->
          <section class="relative flex flex-col items-center justify-center lg:col-span-6">
            <div
              class="relative flex h-[265px] w-[265px] cursor-pointer items-center justify-center sm:h-[325px] sm:w-[325px] lg:h-[360px] lg:w-[360px]"
              @mousemove="onAstroMove"
              @mouseleave="onAstroLeave"
              @click="pulseAstrolabe"
            >
              <div class="celestial-rays rays-dark pointer-events-none absolute h-60 w-60 rounded-full opacity-35 blur-md sm:h-72 sm:w-72 lg:h-80 lg:w-80" />

              <template v-if="pulseKey > 0">
                <div
                  :key="`p1-${pulseKey}`"
                  class="astro-pulse pointer-events-none absolute h-24 w-24 rounded-full border border-amber-300/80"
                />
                <div
                  :key="`p2-${pulseKey}`"
                  class="astro-pulse astro-pulse-delayed pointer-events-none absolute h-24 w-24 rounded-full border border-orange-400/50"
                />
              </template>

              <div class="astrolabe-scene">
                <div
                  class="astrolabe-rig"
                  :style="{
                    transform: `scale(${hoveringAstro ? 1.05 : 1}) rotateX(${tiltX}deg) rotateY(${tiltY}deg)`,
                  }"
                >
                  <div class="astro-layer layer-mater">
                    <svg
                      class="h-full w-full drop-shadow-[0_24px_44px_rgba(0,0,0,0.7)]"
                      viewBox="0 0 340 370"
                      fill="none"
                      aria-hidden="true"
                    >
                      <defs>
                        <radialGradient id="brass-plate" cx="38%" cy="32%" r="72%">
                          <stop offset="0%" stop-color="#422B0C" />
                          <stop offset="52%" stop-color="#241707" />
                          <stop offset="100%" stop-color="#120B03" />
                        </radialGradient>
                        <linearGradient id="brass-rim" x1="20" y1="20" x2="320" y2="350" gradientUnits="userSpaceOnUse">
                          <stop offset="0%" stop-color="#FEF3C7" />
                          <stop offset="45%" stop-color="#F59E0B" />
                          <stop offset="100%" stop-color="#92400E" />
                        </linearGradient>
                      </defs>

                      <circle cx="170" cy="18" r="13" stroke="url(#brass-rim)" stroke-width="3.2" />
                      <circle cx="170" cy="18" r="10.5" stroke="url(#brass-rim)" stroke-width="0.7" opacity="0.55" />
                      <rect x="166" y="29" width="8" height="10" rx="3" fill="url(#brass-plate)" stroke="url(#brass-rim)" stroke-width="1.4" />

                      <path
                        d="M122 66 C130 56, 136 56, 142 46 C148 38, 158 36, 170 36 C182 36, 192 38, 198 46 C204 56, 210 56, 218 66 Z"
                        fill="url(#brass-plate)"
                        stroke="url(#brass-rim)"
                        stroke-width="1.6"
                      />
                      <circle cx="170" cy="49" r="5" stroke="url(#brass-rim)" stroke-width="1.1" opacity="0.8" />
                      <circle cx="152" cy="56" r="3" stroke="url(#brass-rim)" stroke-width="0.9" opacity="0.7" />
                      <circle cx="188" cy="56" r="3" stroke="url(#brass-rim)" stroke-width="0.9" opacity="0.7" />

                      <circle cx="170" cy="204" r="146" fill="url(#brass-plate)" stroke="url(#brass-rim)" stroke-width="2.6" />
                      <circle cx="170" cy="204" r="140" stroke="url(#brass-rim)" stroke-width="0.7" opacity="0.6" />
                      <circle cx="170" cy="204" r="124" stroke="url(#brass-rim)" stroke-width="1.5" />
                      <circle cx="170" cy="204" r="120" stroke="url(#brass-rim)" stroke-width="0.6" opacity="0.5" />

                      <g stroke="url(#brass-rim)">
                        <line
                          v-for="deg in degreeTicks"
                          :key="`t-${deg}`"
                          x1="170"
                          :y1="deg % 30 === 0 ? 59 : deg % 15 === 0 ? 60 : 62"
                          x2="170"
                          :y2="deg % 30 === 0 ? 65 : 66"
                          :stroke-width="deg % 30 === 0 ? 1.4 : 0.75"
                          :opacity="deg % 30 === 0 ? 0.95 : 0.55"
                          :transform="`rotate(${deg} 170 204)`"
                        />
                      </g>

                      <g :transform="`rotate(${activeCity.qiblaDeg} 170 204)`">
                        <polygon points="170,82 167,89 173,89" fill="#FDE68A" opacity="0.95" />
                      </g>

                      <g
                        fill="#FDE68A"
                        font-family="ui-monospace, monospace"
                        font-size="7.2"
                        font-weight="600"
                        text-anchor="middle"
                      >
                        <text
                          v-for="deg in zodiacAngles"
                          :key="`n-${deg}`"
                          x="170"
                          y="75"
                          :transform="`rotate(${deg} 170 204)`"
                        >
                          {{ deg }}°
                        </text>
                      </g>
                    </svg>
                  </div>

                  <div class="astro-layer layer-tympan">
                    <svg class="h-full w-full" viewBox="0 0 340 370" fill="none" aria-hidden="true">
                      <defs>
                        <clipPath id="tympan-clip">
                          <circle cx="170" cy="204" r="119" />
                        </clipPath>
                      </defs>
                      <g clip-path="url(#tympan-clip)" stroke="#F59E0B" opacity="0.52">
                        <line x1="170" y1="84" x2="170" y2="324" stroke-width="0.85" />
                        <line x1="50" y1="204" x2="290" y2="204" stroke-width="0.85" />
                        <circle cx="170" cy="204" r="118" stroke-width="0.7" />
                        <circle cx="170" cy="204" r="82" stroke-width="0.95" />
                        <circle cx="170" cy="204" r="46" stroke-width="0.8" />
                        <circle cx="170" cy="146" r="108" stroke-width="0.85" />
                        <circle cx="170" cy="152" r="92" stroke-width="0.75" />
                        <circle cx="170" cy="158" r="76" stroke-width="0.75" />
                        <circle cx="170" cy="164" r="60" stroke-width="0.75" />
                        <circle cx="170" cy="169" r="44" stroke-width="0.75" />
                        <circle cx="170" cy="174" r="28" stroke-width="0.75" />
                        <circle cx="170" cy="178" r="14" stroke-width="0.7" />
                        <path d="M 60 156 Q 170 198 280 156" stroke-width="0.65" />
                        <path d="M 55 190 Q 170 165 285 190" stroke-width="0.65" />
                        <path d="M 80 110 Q 170 218 260 110" stroke-width="0.65" />
                        <path d="M 110 220 Q 124 274 96 318" stroke-width="0.65" />
                        <path d="M 134 232 Q 144 280 132 324" stroke-width="0.65" />
                        <path d="M 206 232 Q 196 280 208 324" stroke-width="0.65" />
                        <path d="M 230 220 Q 216 274 244 318" stroke-width="0.65" />
                      </g>
                    </svg>
                  </div>

                  <div class="astro-layer layer-rete">
                    <svg
                      class="h-full w-full drop-shadow-[0_4px_12px_rgba(245,158,11,0.38)]"
                      viewBox="0 0 340 370"
                      fill="none"
                      aria-hidden="true"
                    >
                      <defs>
                        <linearGradient id="rete-gold" x1="60" y1="90" x2="280" y2="320" gradientUnits="userSpaceOnUse">
                          <stop offset="0%" stop-color="#FEF9C3" />
                          <stop offset="50%" stop-color="#FBBF24" />
                          <stop offset="100%" stop-color="#D97706" />
                        </linearGradient>
                      </defs>

                      <g class="rete-spin">
                        <circle cx="170" cy="204" r="114" stroke="url(#rete-gold)" stroke-width="2.6" stroke-dasharray="155 45 110 45" />
                        <path d="M 56 204 Q 112 194 170 204 Q 228 214 284 204" stroke="url(#rete-gold)" stroke-width="2.2" />
                        <line x1="170" y1="90" x2="170" y2="318" stroke="url(#rete-gold)" stroke-width="1.6" opacity="0.8" />
                        <circle cx="170" cy="172" r="72" stroke="url(#rete-gold)" stroke-width="9" opacity="0.22" />
                        <circle cx="170" cy="172" r="76.5" stroke="url(#rete-gold)" stroke-width="1.8" />
                        <circle cx="170" cy="172" r="67.5" stroke="url(#rete-gold)" stroke-width="1.5" />
                        <g stroke="url(#rete-gold)" stroke-width="1.2">
                          <line
                            v-for="deg in zodiacAngles"
                            :key="`z-${deg}`"
                            x1="170"
                            y1="95.5"
                            x2="170"
                            y2="104.5"
                            :transform="`rotate(${deg} 170 172)`"
                          />
                        </g>
                        <g fill="url(#rete-gold)">
                          <path d="M 110 144 C 122 146, 130 156, 138 164 C 128 160, 120 155, 110 151 Z" />
                          <path d="M 230 144 C 218 146, 210 156, 202 164 C 212 160, 220 155, 230 151 Z" />
                          <path d="M 96 268 C 114 258, 124 244, 132 232 C 126 248, 118 262, 102 276 Z" />
                          <path d="M 244 268 C 226 258, 216 244, 208 232 C 214 248, 222 262, 238 276 Z" />
                          <path d="M 170 105 C 166 118, 174 126, 170 138 C 165 126, 162 116, 170 105 Z" />
                          <path d="M 170 302 C 165 288, 175 278, 170 264 C 165 276, 162 288, 170 302 Z" />
                          <path d="M 74 204 C 88 198, 98 192, 108 184 C 102 195, 92 204, 74 209 Z" />
                          <path d="M 266 204 C 252 198, 242 192, 232 184 C 238 195, 248 204, 266 209 Z" />
                        </g>
                        <g fill="#FFFBEB">
                          <circle cx="138" cy="164" r="2.2" />
                          <circle cx="202" cy="164" r="2.2" />
                          <circle cx="132" cy="232" r="2.4" />
                          <circle cx="208" cy="232" r="2.4" />
                          <circle cx="170" cy="138" r="2.2" />
                          <circle cx="170" cy="264" r="2.2" />
                        </g>
                      </g>
                    </svg>
                  </div>

                  <div class="astro-layer layer-alidade">
                    <svg
                      class="h-full w-full drop-shadow-[0_6px_14px_rgba(0,0,0,0.5)]"
                      viewBox="0 0 340 370"
                      fill="none"
                      aria-hidden="true"
                    >
                      <g :transform="`rotate(${solarAngleDeg} 170 204)`">
                        <path
                          d="M 42 204 L 64 198 L 154 199 L 154 209 L 64 210 Z"
                          fill="#D97706"
                          stroke="#FEF3C7"
                          stroke-width="1"
                        />
                        <path
                          d="M 298 204 L 276 198 L 186 199 L 186 209 L 276 210 Z"
                          fill="#D97706"
                          stroke="#FEF3C7"
                          stroke-width="1"
                        />
                        <line x1="88" y1="199" x2="88" y2="209" stroke="#FEF3C7" stroke-width="1" />
                        <line x1="112" y1="199" x2="112" y2="209" stroke="#FEF3C7" stroke-width="1" />
                        <line x1="228" y1="199" x2="228" y2="209" stroke="#FEF3C7" stroke-width="1" />
                        <line x1="252" y1="199" x2="252" y2="209" stroke="#FEF3C7" stroke-width="1" />
                      </g>

                      <circle cx="170" cy="204" r="22" fill="#18120B" stroke="#FBBF24" stroke-width="1.8" />
                      <rect
                        x="159"
                        y="193"
                        width="22"
                        height="22"
                        stroke="#FDE68A"
                        stroke-width="1.4"
                        fill="#F59E0B"
                        fill-opacity="0.18"
                      />
                      <rect
                        x="159"
                        y="193"
                        width="22"
                        height="22"
                        transform="rotate(45 170 204)"
                        stroke="#FDE68A"
                        stroke-width="1.4"
                        fill="#F59E0B"
                        fill-opacity="0.18"
                      />
                      <circle cx="170" cy="204" r="5" fill="#FEF3C7" />
                    </svg>
                  </div>
                </div>
              </div>
            </div>

            <!-- Subtle floating astronomical readout below Astrolabe -->
            <div class="mt-2 flex flex-wrap items-center justify-center gap-x-3 gap-y-1 font-mono text-[10px] tracking-wider text-zinc-400/80 sm:text-[10.5px]">
              <button
                type="button"
                title="Click to cycle city (Jakarta / Los Angeles / Makkah / Tokyo)"
                class="group inline-flex cursor-pointer items-center gap-2 rounded-full px-2.5 py-1 transition-all duration-300 hover:bg-white/[0.07] hover:text-amber-200 focus:outline-none focus-visible:ring-1 focus-visible:ring-amber-300/60"
                @click="cycleCity"
              >
                <span class="h-1.5 w-1.5 rounded-full bg-amber-400/80 shadow-[0_0_8px_rgba(251,191,36,0.85)] transition-transform duration-300 group-hover:scale-125" />
                <span>{{ activeCity.name.toUpperCase() }} · {{ cityTime.formatted }} {{ activeCity.label }} · {{ earthSolar.phase }}</span>
              </button>
              <span class="opacity-35">/</span>
              <span>{{ activeCity.qibla }}</span>
            </div>
          </section>
        </main>
      </div>
    </div>

    <!-- VINTAGE STANDING BRASS FLOOR LAMP (responsive height + percentage-anchored pull-chain so it never detaches!) -->
    <div class="fixed bottom-1.5 right-1.5 z-50 flex flex-col items-center select-none sm:bottom-3 sm:right-5">
      <div class="relative flex flex-col items-center">
        <!-- Warm cone glow cast downward from pleated shade when ON -->
        <div
          class="pointer-events-none absolute left-1/2 top-[22%] h-36 w-40 -translate-x-1/2 rounded-full blur-2xl transition-all duration-[1500ms] sm:h-52 sm:w-60"
          :class="isLit ? 'scale-100 opacity-95' : 'scale-50 opacity-0'"
          style="
            background: radial-gradient(
              ellipse at 50% 0%,
              rgba(254, 240, 138, 0.55),
              rgba(245, 158, 11, 0.22) 52%,
              transparent 80%
            );
          "
        />

        <!-- Floor warm reflection pool beneath the pedestal base -->
        <div
          class="pointer-events-none absolute bottom-0 left-1/2 h-4 w-20 -translate-x-1/2 rounded-full blur-md transition-opacity duration-1000 sm:h-5 sm:w-28"
          :class="isLit ? 'opacity-65' : 'opacity-15'"
          style="background: radial-gradient(ellipse, rgba(251, 191, 36, 0.45), transparent 72%)"
        />

        <!-- Sculpted Vintage Brass Floor Lamp SVG -->
        <svg
          class="pointer-events-none h-[245px] w-[88px] drop-shadow-[0_14px_24px_rgba(0,0,0,0.85)] sm:h-[345px] sm:w-[126px] lg:h-[410px] lg:w-[148px]"
          viewBox="0 0 140 410"
          fill="none"
          aria-hidden="true"
        >
          <defs>
            <!-- Cylindrical turned antique-brass specular gradient -->
            <linearGradient id="brass-metal" x1="48" y1="0" x2="92" y2="0" gradientUnits="userSpaceOnUse">
              <stop offset="0%" :stop-color="isLit ? '#452408' : '#17110b'" />
              <stop offset="22%" :stop-color="isLit ? '#b47824' : '#3a2c1c'" />
              <stop offset="42%" :stop-color="isLit ? '#fff2be' : '#735a39'" />
              <stop offset="56%" :stop-color="isLit ? '#d9962b' : '#4a3822'" />
              <stop offset="80%" :stop-color="isLit ? '#7a4710' : '#241b11'" />
              <stop offset="100%" :stop-color="isLit ? '#3b1e06' : '#120d08'" />
            </linearGradient>

            <!-- Wide brass gradient for pedestal base -->
            <linearGradient id="brass-base" x1="26" y1="0" x2="114" y2="0" gradientUnits="userSpaceOnUse">
              <stop offset="0%" :stop-color="isLit ? '#3b1e06' : '#120d08'" />
              <stop offset="24%" :stop-color="isLit ? '#a86c1e' : '#382a1a'" />
              <stop offset="44%" :stop-color="isLit ? '#fef0b8' : '#6c5435'" />
              <stop offset="60%" :stop-color="isLit ? '#c98523' : '#44331f'" />
              <stop offset="84%" :stop-color="isLit ? '#663a0c' : '#1f170e'" />
              <stop offset="100%" :stop-color="isLit ? '#2c1504' : '#0f0b07'" />
            </linearGradient>

            <!-- Inner bulb warmth shining through the center of the pleated shade -->
            <radialGradient id="shade-bulb-core" cx="50%" cy="56%" r="54%">
              <stop offset="0%" stop-color="#FFFDF0" stop-opacity="0.96" />
              <stop offset="32%" stop-color="#FDE68A" stop-opacity="0.82" />
              <stop offset="68%" stop-color="#D97706" stop-opacity="0.42" />
              <stop offset="100%" stop-color="#78350F" stop-opacity="0.08" />
            </radialGradient>

            <!-- Lampshade trim braid gradient -->
            <linearGradient id="shade-trim" x1="14" y1="0" x2="126" y2="0" gradientUnits="userSpaceOnUse">
              <stop offset="0%" :stop-color="isLit ? '#8a5a2b' : '#261e16'" />
              <stop offset="35%" :stop-color="isLit ? '#f3d8a8' : '#574634'" />
              <stop offset="52%" :stop-color="isLit ? '#fff3d6' : '#6e5942'" />
              <stop offset="72%" :stop-color="isLit ? '#c89b62' : '#403224'" />
              <stop offset="100%" :stop-color="isLit ? '#754920' : '#1f1812'" />
            </linearGradient>

            <clipPath id="shade-clip">
              <path d="M34 27 Q70 23.5 106 27 L128 113 Q70 117.5 12 113 Z" />
            </clipPath>
          </defs>

          <!-- Ornate Sculpted Turned Brass Top Finial (Damascus/Victorian spire) -->
          <circle cx="70" cy="4.2" r="2.1" fill="url(#brass-metal)" />
          <path
            d="M70 5.5 C73.2 8 74.2 10.6 73.2 13.4 C72.4 15.2 71.2 16 70 16.4 C68.8 16 67.6 15.2 66.8 13.4 C65.8 10.6 66.8 8 70 5.5 Z"
            fill="url(#brass-metal)"
          />
          <ellipse cx="70" cy="11.2" rx="4.2" ry="1.1" :fill="isLit ? '#fef3c7' : '#574632'" opacity="0.55" />
          <ellipse cx="70" cy="17.2" rx="5.2" ry="1.6" fill="url(#brass-metal)" />
          <path d="M66.2 18.4 L73.8 18.4 L75.8 23.2 L64.2 23.2 Z" fill="url(#brass-metal)" />
          <ellipse cx="70" cy="24" rx="8.4" ry="2.2" fill="url(#brass-metal)" />
          <ellipse cx="70" cy="24.2" rx="5.5" ry="0.9" :fill="isLit ? '#fff7d6' : '#6e5942'" opacity="0.5" />

          <!-- Vintage Curved Pleated Fabric Lampshade (15 alternating 3D shaded pleats) -->
          <g clip-path="url(#shade-clip)">
            <rect
              x="12"
              y="23"
              width="116"
              height="95"
              :fill="isLit ? '#b57e42' : '#1b1612'"
              class="transition-all duration-700"
            />
            <polygon
              v-for="(pleat, pi) in shadePleats"
              :key="`pl-${pi}`"
              :points="pleat.points"
              :fill="
                isLit
                  ? pleat.isLight
                    ? `rgba(255, 243, 210, ${0.44 + pleat.centerGlow * 0.44})`
                    : `rgba(104, 52, 14, ${0.48 - pleat.centerGlow * 0.24})`
                  : pleat.isLight
                    ? `rgba(128, 102, 74, ${0.2 + pleat.centerGlow * 0.16})`
                    : 'rgba(9, 7, 5, 0.62)'
              "
              class="transition-all duration-700"
            />
            <!-- Crisp pleat ridge highlights & fine woven silk grain lines -->
            <polygon
              v-for="(pleat, pi) in shadePleats"
              :key="`pl-edge-${pi}`"
              :points="pleat.points"
              fill="none"
              :stroke="isLit ? 'rgba(255,250,230,0.22)' : 'rgba(255,235,205,0.06)'"
              stroke-width="0.65"
            />
            <!-- Inner incandescent bulb radiance shining warmly through center pleats -->
            <rect
              x="12"
              y="23"
              width="116"
              height="95"
              fill="url(#shade-bulb-core)"
              :opacity="isLit ? 0.94 : 0"
              class="transition-opacity duration-1000"
            />
            <!-- Top & bottom soft curved fabric shadow vignette -->
            <rect x="12" y="23" width="116" height="12" fill="rgba(18,12,6,0.25)" />
            <rect x="12" y="104" width="116" height="12" fill="rgba(18,12,6,0.26)" />
          </g>

          <!-- Curved Piped Top & Bottom Braided Gold Trim + Subtle Decorative Scallop Edge -->
          <path d="M33.5 27 Q70 23.2 106.5 27" stroke="url(#shade-trim)" stroke-width="3.2" stroke-linecap="round" fill="none" />
          <path d="M35 28.6 Q70 25.2 105 28.6" :stroke="isLit ? 'rgba(255,248,220,0.55)' : 'rgba(255,230,190,0.14)'" stroke-width="0.7" fill="none" />
          <path d="M11.5 112.8 Q70 117.5 128.5 112.8" stroke="url(#shade-trim)" stroke-width="3.8" stroke-linecap="round" fill="none" />
          <path d="M13.5 111.2 Q70 115.6 126.5 111.2" :stroke="isLit ? 'rgba(255,248,220,0.5)' : 'rgba(255,230,190,0.12)'" stroke-width="0.7" fill="none" />
          <!-- Fine braided fringe dots along lower shade trim -->
          <path
            d="M14 115 Q70 119.5 126 115"
            :stroke="isLit ? '#eab308' : '#4a3a28'"
            stroke-width="1.3"
            stroke-dasharray="1.4 3.2"
            stroke-linecap="round"
            opacity="0.75"
            fill="none"
          />

          <!-- Inner dark recess + warm glowing bulb peek beneath shade -->
          <ellipse cx="70" cy="116" rx="48" ry="3.2" :fill="isLit ? '#6b340a' : '#0b0907'" opacity="0.72" />
          <ellipse
            cx="70"
            cy="116.5"
            rx="19"
            ry="4"
            :fill="isLit ? '#FFFBEB' : '#241d16'"
            :opacity="isLit ? 0.96 : 0.45"
          />

          <!-- Upper Turned Brass Socket Cup, Harp Collar & Fluted Neck -->
          <path d="M60.5 117 L79.5 117 L76.5 125 L63.5 125 Z" fill="url(#brass-metal)" />
          <ellipse cx="70" cy="126.2" rx="10.5" ry="2.7" fill="url(#brass-metal)" />
          <ellipse cx="70" cy="129.6" rx="7.2" ry="2.1" fill="url(#brass-metal)" />
          <path d="M64.8 130.8 C62.5 135.5 64 139.5 66 143 L74 143 C76 139.5 77.5 135.5 75.2 130.8 Z" fill="url(#brass-metal)" />
          <ellipse cx="70" cy="143.5" rx="7.5" ry="1.8" fill="url(#brass-metal)" />

          <!-- Fluted Upper Brass Column (vertical reeding grooves + specular highlights) -->
          <rect x="66.4" y="144.5" width="7.2" height="58" fill="url(#brass-metal)" />
          <line x1="68.2" y1="146" x2="68.2" y2="201" :stroke="isLit ? 'rgba(69,36,8,0.45)' : 'rgba(0,0,0,0.4)'" stroke-width="0.65" />
          <line x1="69.8" y1="146" x2="69.8" y2="201" :stroke="isLit ? 'rgba(255,252,230,0.68)' : 'rgba(255,235,195,0.18)'" stroke-width="0.85" />
          <line x1="71.8" y1="146" x2="71.8" y2="201" :stroke="isLit ? 'rgba(69,36,8,0.4)' : 'rgba(0,0,0,0.35)'" stroke-width="0.65" />

          <!-- Upper-Third Engraved Beaded Collar -->
          <ellipse cx="70" cy="203.5" rx="8.2" ry="2" fill="url(#brass-metal)" />
          <ellipse cx="70" cy="206.5" rx="5.8" ry="2.2" fill="url(#brass-metal)" />
          <ellipse cx="70" cy="209.5" rx="8.2" ry="2" fill="url(#brass-metal)" />

          <!-- Middle Fluted Brass Shaft -->
          <rect x="66.4" y="210.5" width="7.2" height="44" fill="url(#brass-metal)" />
          <line x1="68.2" y1="212" x2="68.2" y2="253" :stroke="isLit ? 'rgba(69,36,8,0.45)' : 'rgba(0,0,0,0.4)'" stroke-width="0.65" />
          <line x1="69.8" y1="212" x2="69.8" y2="253" :stroke="isLit ? 'rgba(255,252,230,0.65)' : 'rgba(255,235,195,0.16)'" stroke-width="0.85" />
          <line x1="71.8" y1="212" x2="71.8" y2="253" :stroke="isLit ? 'rgba(69,36,8,0.4)' : 'rgba(0,0,0,0.35)'" stroke-width="0.65" />

          <!-- Mid-Column Ornate Turned Node (Double Ring + Carved Sphere) -->
          <ellipse cx="70" cy="255.5" rx="9.2" ry="2.2" fill="url(#brass-metal)" />
          <ellipse cx="70" cy="260.5" rx="7.6" ry="4.4" fill="url(#brass-metal)" />
          <ellipse cx="70" cy="260.5" rx="7.2" ry="1" :stroke="isLit ? '#fef3c7' : '#574632'" stroke-width="0.6" opacity="0.55" />
          <ellipse cx="70" cy="265.5" rx="9.2" ry="2.2" fill="url(#brass-metal)" />

          <!-- Lower Tapered Fluted Brass Shaft -->
          <path d="M66.2 267 L73.8 267 L74.4 316 L65.6 316 Z" fill="url(#brass-metal)" />
          <line x1="68.2" y1="269" x2="67.8" y2="314" :stroke="isLit ? 'rgba(69,36,8,0.45)' : 'rgba(0,0,0,0.4)'" stroke-width="0.65" />
          <line x1="69.9" y1="269" x2="69.9" y2="314" :stroke="isLit ? 'rgba(255,252,230,0.62)' : 'rgba(255,235,195,0.15)'" stroke-width="0.85" />
          <line x1="71.8" y1="269" x2="72.2" y2="314" :stroke="isLit ? 'rgba(69,36,8,0.4)' : 'rgba(0,0,0,0.35)'" stroke-width="0.65" />

          <!-- Classic Sculpted Turned Urn / Baluster Swell near Pedestal -->
          <ellipse cx="70" cy="317.5" rx="10.2" ry="2.4" fill="url(#brass-metal)" />
          <path
            d="M63.5 319.5 C57 326 56 335 61.5 343 C63.8 346.2 64.5 349.5 64.5 352.5 L75.5 352.5 C75.5 349.5 76.2 346.2 78.5 343 C84 335 83 326 76.5 319.5 Z"
            fill="url(#brass-metal)"
          />
          <path d="M62 332 Q70 335 78 332" :stroke="isLit ? 'rgba(255,248,215,0.55)' : 'rgba(255,230,190,0.15)'" stroke-width="0.8" fill="none" />
          <ellipse cx="70" cy="354" rx="12.5" ry="2.9" fill="url(#brass-metal)" />
          <rect x="62.5" y="355.5" width="15" height="7.5" fill="url(#brass-metal)" />

          <!-- Multi-Tiered Architectural Weighted Brass Pedestal Base -->
          <path d="M50 369.5 Q70 358.5 90 369.5 L96 377.5 L44 377.5 Z" fill="url(#brass-base)" />
          <line x1="46" y1="377.5" x2="94" y2="377.5" stroke="rgba(12,7,2,0.55)" stroke-width="1" />
          <rect x="39" y="378" width="62" height="4.8" rx="2.2" fill="url(#brass-base)" />
          <line x1="41" y1="379.4" x2="99" y2="379.4" :stroke="isLit ? 'rgba(255,248,215,0.5)' : 'rgba(255,230,180,0.12)'" stroke-width="0.7" />
          <path d="M35 382.8 L105 382.8 L111.5 394 L28.5 394 Z" fill="url(#brass-base)" />
          <line x1="30" y1="394" x2="110" y2="394" stroke="rgba(12,7,2,0.6)" stroke-width="1" />
          <rect x="24" y="394.5" width="92" height="7.5" rx="3.2" fill="url(#brass-base)" />
          <line
            x1="31"
            y1="396.2"
            x2="109"
            y2="396.2"
            :stroke="isLit ? 'rgba(255,246,204,0.52)' : 'rgba(255,230,180,0.14)'"
            stroke-width="0.9"
          />
        </svg>

        <!-- Interactive Ornate Beaded Brass Pull-Chain & Acorn Tassel (percentage-anchored to shade rim across all breakpoints!) -->
        <div
          role="switch"
          tabindex="0"
          :aria-checked="isLit"
          aria-label="Pull vintage lamp chain"
          class="group absolute left-[63.5%] top-[27.2%] z-50 flex origin-top cursor-grab flex-col items-center rounded-full focus:outline-none focus-visible:ring-2 focus-visible:ring-amber-300/70 active:cursor-grabbing"
          :class="cordSwing ? 'cord-pendulum' : !isDraggingCord ? 'cord-idle-sway' : ''"
          @pointerdown="onCordPointerDown"
          @pointermove="onCordPointerMove"
          @pointerup="onCordPointerUp"
          @pointercancel="onCordPointerUp"
          @keydown="onCordKeydown"
        >
          <svg
            class="overflow-visible transition-transform duration-300 group-hover:scale-105"
            width="24"
            :height="68 + pullOffset"
            :viewBox="`0 0 24 ${68 + pullOffset}`"
            fill="none"
            aria-hidden="true"
          >
            <defs>
              <radialGradient id="bead-gold" cx="35%" cy="30%" r="65%">
                <stop offset="0%" stop-color="#FFFBEB" />
                <stop offset="45%" stop-color="#FBBF24" />
                <stop offset="100%" stop-color="#92400E" />
              </radialGradient>
              <linearGradient id="acorn-brass" x1="5" y1="0" x2="19" y2="0" gradientUnits="userSpaceOnUse">
                <stop offset="0%" stop-color="#78350F" />
                <stop offset="32%" stop-color="#FEF08A" />
                <stop offset="58%" stop-color="#D97706" />
                <stop offset="100%" stop-color="#451A03" />
              </linearGradient>
            </defs>

            <!-- Fine inner wire connecting the brass beads -->
            <line
              x1="12"
              y1="0"
              x2="12"
              :y2="40 + pullOffset"
              stroke="rgba(251,191,36,0.5)"
              stroke-width="0.9"
            />

            <!-- Individual gleaming brass beads -->
            <circle
              v-for="(bead, bi) in chainBeads"
              :key="`b-${bi}`"
              cx="12"
              :cy="bead.cy"
              r="1.75"
              fill="url(#bead-gold)"
            />

            <!-- Ornate Turned Brass Acorn / Bell Tassel at bottom of chain -->
            <g :transform="`translate(0, ${40 + pullOffset})`">
              <!-- Soft beacon halo when lamp is OFF so user notices the pull handle -->
              <circle
                v-if="!isLit"
                cx="12"
                cy="11"
                r="11"
                fill="rgba(251,191,36,0.18)"
                class="tassel-beacon"
              />
              <!-- Top attachment ring -->
              <circle cx="12" cy="2.5" r="2.2" stroke="#FDE68A" stroke-width="1" fill="none" />
              <!-- Acorn ribbed cap -->
              <path d="M7.5 7 C8 4.5 16 4.5 16.5 7 L17 9 L7 9 Z" fill="url(#acorn-brass)" />
              <line x1="7.2" y1="8.8" x2="16.8" y2="8.8" stroke="#FEF3C7" stroke-width="0.7" opacity="0.8" />
              <!-- Sculpted teardrop brass body -->
              <path
                d="M7.6 9.4 C7.4 14.2 9.4 17.8 12 19.6 C14.6 17.8 16.6 14.2 16.4 9.4 Z"
                fill="url(#acorn-brass)"
                stroke="rgba(254,243,199,0.45)"
                stroke-width="0.5"
              />
              <!-- Specular highlight streak on acorn -->
              <path d="M9.8 10.6 C9.6 13.4 10.2 15.6 11.1 17" stroke="#FFFBEB" stroke-width="0.9" stroke-linecap="round" opacity="0.75" />
              <!-- Bottom finial knob -->
              <circle cx="12" cy="20.4" r="1.5" fill="url(#bead-gold)" />
              <!-- Fine antique silk tassel threads -->
              <g stroke="#D97706" stroke-width="0.7" stroke-linecap="round" opacity="0.75">
                <line x1="11.2" y1="21.6" x2="10.4" y2="27" />
                <line x1="12" y1="21.8" x2="12" y2="27.8" />
                <line x1="12.8" y1="21.6" x2="13.6" y2="27" />
              </g>
            </g>
          </svg>
        </div>
      </div>
    </div>
  </div>
</template>

<style scoped>
.lamp-reveal-layer {
  transition:
    clip-path 1.85s cubic-bezier(0.16, 1, 0.3, 1),
    opacity 1.3s cubic-bezier(0.16, 1, 0.3, 1);
}

.lamp-hidden {
  clip-path: circle(0px at calc(100% - 48px) calc(100% - 175px));
  opacity: 0;
}

.lamp-revealed {
  clip-path: circle(175% at calc(100% - 48px) calc(100% - 175px));
  opacity: 1;
}

@media (min-width: 640px) {
  .lamp-hidden {
    clip-path: circle(0px at calc(100% - 76px) calc(100% - 295px));
  }
  .lamp-revealed {
    clip-path: circle(165% at calc(100% - 76px) calc(100% - 295px));
  }
}

.earth-globe {
  background: radial-gradient(
    ellipse 55% 22% at 50% 0%,
    #1e3a8a 0%,
    #0b1530 26%,
    #050814 55%,
    #020307 100%
  );
  border-top: 1.5px solid rgba(147, 197, 253, 0.55);
}

.cord-idle-sway {
  animation: idleSway 5.5s ease-in-out infinite;
}

@keyframes idleSway {
  0%,
  100% {
    transform: rotate(-1.4deg);
  }
  50% {
    transform: rotate(1.4deg);
  }
}

.cord-pendulum {
  animation: cordSwing 1.25s cubic-bezier(0.22, 1, 0.36, 1);
}

@keyframes cordSwing {
  0% {
    transform: rotate(0deg);
  }
  18% {
    transform: rotate(-10deg);
  }
  42% {
    transform: rotate(6.5deg);
  }
  68% {
    transform: rotate(-3deg);
  }
  85% {
    transform: rotate(1.2deg);
  }
  100% {
    transform: rotate(0deg);
  }
}

.tassel-beacon {
  animation: tasselPulse 2.8s ease-in-out infinite;
}

@keyframes tasselPulse {
  0%,
  100% {
    opacity: 0.22;
    transform: scale(0.85);
    transform-origin: 12px 11px;
  }
  50% {
    opacity: 0.72;
    transform: scale(1.25);
    transform-origin: 12px 11px;
  }
}

.shooting-star {
  position: absolute;
  height: 1.5px;
  width: 110px;
  border-radius: 9999px;
  background: linear-gradient(90deg, rgba(255, 255, 255, 0.92), rgba(186, 230, 253, 0.35) 45%, transparent);
  opacity: 0;
  transform: rotate(-22deg);
}

.shooting-star-1 {
  top: 14%;
  left: 68%;
  animation: meteor 9.5s linear 2.5s infinite;
}

.shooting-star-2 {
  top: 26%;
  left: 28%;
  animation: meteor 13s linear 7.2s infinite;
}

@keyframes meteor {
  0% {
    opacity: 0;
    transform: translate3d(0, 0, 0) rotate(-22deg) scaleX(0.4);
  }
  4% {
    opacity: 0.95;
    transform: translate3d(-45px, 18px, 0) rotate(-22deg) scaleX(1);
  }
  12% {
    opacity: 0;
    transform: translate3d(-240px, 98px, 0) rotate(-22deg) scaleX(0.7);
  }
  100% {
    opacity: 0;
    transform: translate3d(-240px, 98px, 0) rotate(-22deg) scaleX(0.7);
  }
}

.cta-primary {
  box-shadow:
    inset 0 1px 0 rgba(255, 255, 255, 0.5),
    0 12px 32px -10px rgba(251, 191, 36, 0.55);
}

.cta-primary:hover {
  box-shadow:
    inset 0 1px 0 rgba(255, 255, 255, 0.65),
    0 16px 38px -8px rgba(251, 191, 36, 0.72);
}

.glass-btn {
  box-shadow: inset 0 1px 0 rgba(255, 255, 255, 0.12);
}

.cta-shimmer::after {
  content: '';
  position: absolute;
  inset: 0;
  transform: translateX(-120%) skewX(-20deg);
  background: linear-gradient(90deg, transparent, rgba(255, 255, 255, 0.4), transparent);
  transition: transform 0.85s cubic-bezier(0.16, 1, 0.3, 1);
}

.cta-shimmer:hover::after {
  transform: translateX(130%) skewX(-20deg);
}

.astrolabe-scene {
  width: 245px;
  height: 266px;
  perspective: 1100px;
  display: flex;
  align-items: center;
  justify-content: center;
}

.astrolabe-rig {
  position: relative;
  width: 236px;
  height: 258px;
  transform-style: preserve-3d;
  transition: transform 0.18s cubic-bezier(0.22, 1, 0.36, 1);
}

@media (min-width: 640px) {
  .astrolabe-scene {
    width: 295px;
    height: 320px;
  }
  .astrolabe-rig {
    width: 286px;
    height: 312px;
  }
}

@media (min-width: 1024px) {
  .astrolabe-scene {
    width: 320px;
    height: 348px;
  }
  .astrolabe-rig {
    width: 310px;
    height: 338px;
  }
}

.astro-layer {
  position: absolute;
  inset: 0;
  pointer-events: none;
  transform-style: preserve-3d;
}

.layer-mater {
  transform: translateZ(0px);
}
.layer-tympan {
  transform: translateZ(7px);
}
.layer-rete {
  transform: translateZ(16px);
}
.layer-alidade {
  transform: translateZ(26px);
}

.rete-spin {
  transform-origin: 170px 204px;
  animation: reteRotate 48s linear infinite;
}

@keyframes reteRotate {
  from {
    transform: rotate(0deg);
  }
  to {
    transform: rotate(360deg);
  }
}

.celestial-rays {
  animation: spinRays 40s linear infinite;
}

.rays-dark {
  background: conic-gradient(
    from 0deg,
    transparent 0deg,
    rgba(251, 191, 36, 0.16) 14deg,
    transparent 34deg,
    transparent 90deg,
    rgba(249, 115, 22, 0.12) 108deg,
    transparent 130deg,
    transparent 180deg,
    rgba(251, 191, 36, 0.16) 196deg,
    transparent 220deg,
    transparent 270deg,
    rgba(249, 115, 22, 0.12) 288deg,
    transparent 310deg
  );
}

.astro-pulse-delayed {
  animation-delay: 0.18s;
}

@keyframes spinRays {
  from {
    transform: rotate(0deg);
  }
  to {
    transform: rotate(360deg);
  }
}

.star-twinkle {
  animation: twinkle 3.6s ease-in-out infinite;
}

.astro-pulse {
  animation: shockwave 0.9s cubic-bezier(0.16, 1, 0.3, 1) forwards;
}

@keyframes twinkle {
  0%,
  100% {
    opacity: 0.25;
    transform: translate(-50%, -50%) scale(0.8);
  }
  50% {
    opacity: 0.95;
    transform: translate(-50%, -50%) scale(1.3);
  }
}

@keyframes shockwave {
  from {
    opacity: 0.85;
    transform: scale(0.6);
  }
  to {
    opacity: 0;
    transform: scale(3.6);
  }
}

@media (prefers-reduced-motion: reduce) {
  .rete-spin,
  .celestial-rays,
  .star-twinkle,
  .astro-pulse,
  .tassel-beacon,
  .cord-idle-sway,
  .cord-pendulum,
  .shooting-star {
    animation: none;
  }
}
</style>
