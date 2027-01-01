<script setup>
import { computed, onUnmounted, ref, watch } from 'vue';

const props = defineProps({
  columns: { type: Array, required: true },
  rows: { type: Array, default: () => [] },
  rowKey: { type: String, default: 'id' },
  loading: { type: Boolean, default: false },
  searchable: { type: Boolean, default: true },
  mode: { type: String, default: 'client' },
  hasMore: { type: Boolean, default: false },
  nextCursor: { type: [String, Number, null], default: null },
  pageSize: { type: Number, default: 25 },
  maxHeight: { type: String, default: '65vh' },
  emptyText: { type: String, default: 'No data' },
  clickableRows: { type: Boolean, default: false },
});
const emit = defineEmits(['loadMore', 'search', 'sort', 'rowClick']);

const query = ref('');
const sortKey = ref('');
const sortDir = ref('asc');
const page = ref(1);
const isServer = computed(() => props.mode === 'server' || props.mode === 'cursor');

let searchTimer = null;
watch(query, (val) => {
  page.value = 1;
  if (!isServer.value) return;
  clearTimeout(searchTimer);
  searchTimer = setTimeout(() => emit('search', val.trim()), 300);
});

onUnmounted(() => {
  if (searchTimer) clearTimeout(searchTimer);
});

const toggleSort = (col) => {
  if (!col.sortable) return;
  if (sortKey.value === col.key) {
    sortDir.value = sortDir.value === 'asc' ? 'desc' : 'asc';
  } else {
    sortKey.value = col.key;
    sortDir.value = 'asc';
  }
  if (isServer.value) emit('sort', { key: sortKey.value, dir: sortDir.value });
};

const filtered = computed(() => {
  if (isServer.value) return props.rows;
  const q = query.value.trim().toLowerCase();
  let list = q
    ? props.rows.filter((r) => props.columns.some((c) => String(r[c.key] ?? '').toLowerCase().includes(q)))
    : [...props.rows];
  if (sortKey.value) {
    const dir = sortDir.value === 'asc' ? 1 : -1;
    list.sort((a, b) => String(a[sortKey.value] ?? '').localeCompare(String(b[sortKey.value] ?? ''), undefined, { numeric: true }) * dir);
  }
  return list;
});

const pageCount = computed(() => Math.max(1, Math.ceil(filtered.value.length / props.pageSize)));
const visible = computed(() =>
  isServer.value ? filtered.value : filtered.value.slice((page.value - 1) * props.pageSize, page.value * props.pageSize)
);

const onScroll = (e) => {
  if (props.mode !== 'cursor' || !props.hasMore || props.loading) return;
  const el = e.target;
  if (el.scrollTop + el.clientHeight >= el.scrollHeight - 48) emit('loadMore', props.nextCursor);
};

const alignClass = (c) => (c.align === 'right' ? 'text-right' : c.align === 'center' ? 'text-center' : 'text-left');
</script>

<template>
  <div class="overflow-hidden rounded-2xl border border-white/[0.08] bg-white/[0.025] backdrop-blur-md">
    <div v-if="searchable || $slots.toolbar" class="flex flex-wrap items-center justify-between gap-3 border-b border-white/[0.08] px-4 py-3">
      <input
        v-if="searchable"
        v-model="query"
        type="search"
        placeholder="Search..."
        class="w-full max-w-xs rounded-xl border border-white/[0.12] bg-black/45 px-3.5 py-1.5 text-sm text-zinc-100 placeholder-zinc-500 focus:border-amber-400/60 focus:outline-none focus:ring-2 focus:ring-amber-400/20"
      />
      <slot name="toolbar" />
    </div>
    <div class="overflow-auto" :style="{ maxHeight, overflowAnchor: 'none' }" @scroll.passive="onScroll">
      <table class="min-w-full text-sm">
        <thead class="sticky top-0 z-10 bg-[#07090f] text-xs uppercase tracking-wide text-zinc-400">
          <tr>
            <th
              v-for="col in columns"
              :key="col.key"
              :style="col.width ? { width: col.width } : undefined"
              :class="[alignClass(col), col.sortable ? 'cursor-pointer select-none hover:text-amber-200' : '']"
              class="whitespace-nowrap px-4 py-2.5 font-semibold"
              :aria-sort="sortKey === col.key ? (sortDir === 'asc' ? 'ascending' : 'descending') : undefined"
              @click="toggleSort(col)"
            >
              {{ col.label }}<span v-if="sortKey === col.key">{{ sortDir === 'asc' ? ' ↑' : ' ↓' }}</span>
            </th>
            <th v-if="$slots.actions" class="whitespace-nowrap px-4 py-2.5 text-right font-semibold">Actions</th>
          </tr>
        </thead>
        <tbody class="divide-y divide-white/[0.06] text-zinc-200">
          <tr
            v-for="row in visible"
            :key="row[rowKey]"
            :class="clickableRows ? 'cursor-pointer' : ''"
            class="transition-colors hover:bg-white/[0.03]"
            @click="clickableRows && emit('rowClick', row)"
          >
            <td v-for="col in columns" :key="col.key" :class="alignClass(col)" class="px-4 py-2.5">
              <slot :name="`cell-${col.key}`" :row="row" :value="row[col.key]">{{ row[col.key] }}</slot>
            </td>
            <td v-if="$slots.actions" class="whitespace-nowrap px-4 py-2.5 text-right" @click.stop>
              <slot name="actions" :row="row" />
            </td>
          </tr>
          <tr v-if="loading">
            <td :colspan="columns.length + ($slots.actions ? 1 : 0)" class="px-4 py-4 text-center text-zinc-500">Loading...</td>
          </tr>
          <tr v-else-if="visible.length === 0">
            <td :colspan="columns.length + ($slots.actions ? 1 : 0)" class="px-4 py-10 text-center text-zinc-500">
              <slot name="empty">{{ emptyText }}</slot>
            </td>
          </tr>
        </tbody>
      </table>
    </div>
    <div v-if="mode === 'cursor' && hasMore" class="border-t border-white/[0.08] px-4 py-2 text-center">
      <button type="button" :disabled="loading" class="cursor-pointer text-xs font-medium text-amber-300 hover:text-amber-200 disabled:opacity-50" @click="emit('loadMore', nextCursor)">Load more</button>
    </div>
    <div v-else-if="!isServer && pageCount > 1" class="flex flex-wrap items-center justify-between gap-2 border-t border-white/[0.08] px-4 py-2.5 text-xs text-zinc-400">
      <span>Page {{ page }} / {{ pageCount }} · {{ filtered.length }} rows</span>
      <div class="flex gap-2">
        <button type="button" :disabled="page <= 1" class="cursor-pointer rounded-full border border-white/[0.14] px-3 py-1 transition-colors hover:bg-white/[0.08] disabled:opacity-40" @click="page--">Prev</button>
        <button type="button" :disabled="page >= pageCount" class="cursor-pointer rounded-full border border-white/[0.14] px-3 py-1 transition-colors hover:bg-white/[0.08] disabled:opacity-40" @click="page++">Next</button>
      </div>
    </div>
  </div>
</template>
