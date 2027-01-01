<script setup>
import { computed, nextTick, onMounted, onUnmounted, ref, watch } from 'vue';

const props = defineProps({
  open: { type: Boolean, default: false },
  title: { type: String, required: true },
  description: { type: String, default: '' },
  size: { type: String, default: 'md' },
  maxWidth: { type: String, default: '' },
});
const emit = defineEmits(['update:open']);

const width = computed(() => props.maxWidth || ({ sm: '420px', md: '520px', lg: '680px', xl: '880px' }[props.size] ?? '520px'));
const uid = `vmodal-${Math.random().toString(36).slice(2, 9)}`;
const panel = ref(null);
const close = () => emit('update:open', false);

const focusables = () =>
  panel.value
    ? [...panel.value.querySelectorAll('a[href],button:not([disabled]),input:not([disabled]),select:not([disabled]),textarea:not([disabled]),[tabindex]:not([tabindex="-1"])')]
    : [];

const onKeydown = (e) => {
  if (!props.open) return;
  if (e.key === 'Escape') close();
  if (e.key !== 'Tab') return;
  const items = focusables();
  if (items.length === 0) return;
  const first = items[0];
  const last = items[items.length - 1];
  if (e.shiftKey && document.activeElement === first) {
    e.preventDefault();
    last.focus();
  } else if (!e.shiftKey && document.activeElement === last) {
    e.preventDefault();
    first.focus();
  }
};

watch(
  () => props.open,
  async (open) => {
    document.body.style.overflow = open ? 'hidden' : '';
    if (!open) return;
    await nextTick();
    (focusables()[0] ?? panel.value)?.focus();
  }
);

onMounted(() => window.addEventListener('keydown', onKeydown));
onUnmounted(() => {
  document.body.style.overflow = '';
  window.removeEventListener('keydown', onKeydown);
});
</script>

<template>
  <Teleport to="body">
    <div
      v-if="open"
      role="dialog"
      aria-modal="true"
      :aria-labelledby="`${uid}-title`"
      :aria-describedby="description ? `${uid}-desc` : undefined"
      class="fixed inset-0 z-50 flex items-center justify-center bg-black/50 p-4 backdrop-blur-[2px]"
      @click.self="close"
    >
      <div
        ref="panel"
        tabindex="-1"
        class="flex max-h-[90dvh] w-[92vw] flex-col overflow-hidden rounded-2xl border border-white/[0.1] bg-[#0a0d16] text-zinc-100 shadow-2xl focus:outline-none"
        :style="{ maxWidth: width }"
      >
        <div class="flex shrink-0 items-start justify-between gap-4 border-b border-white/[0.08] px-5 py-4">
          <div>
            <h3 :id="`${uid}-title`" class="text-sm font-semibold tracking-tight text-white">{{ title }}</h3>
            <p v-if="description" :id="`${uid}-desc`" class="mt-0.5 text-xs text-zinc-400">{{ description }}</p>
          </div>
          <button type="button" aria-label="Close dialog" class="flex h-7 w-7 items-center justify-center rounded-md text-zinc-400 hover:bg-white/[0.08] hover:text-white" @click="close">&times;</button>
        </div>
        <div class="min-h-0 flex-1 overflow-y-auto px-5 py-4">
          <slot />
        </div>
        <div v-if="$slots.footer" class="flex shrink-0 items-center justify-end gap-2 border-t border-white/[0.08] bg-black/40 px-5 py-3.5">
          <slot name="footer" />
        </div>
      </div>
    </div>
  </Teleport>
</template>
