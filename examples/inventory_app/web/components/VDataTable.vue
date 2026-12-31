<script setup>
import { computed, ref, watch } from 'vue';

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
  <div class="overflow-hidden rounded-xl border border-slate-800 bg-slate-900">
    <div v-if="searchable || $slots.toolbar" class="flex items-center justify-between gap-3 border-b border-slate-800 px-4 py-3">
      <input
        v-if="searchable"
        v-model="query"
        type="search"
        placeholder="Search..."
        class="w-full max-w-xs rounded-lg border border-slate-700 bg-slate-950 px-3 py-1.5 text-sm text-slate-100 placeholder-slate-500 focus:outline-none focus:ring-2 focus:ring-rose-500"
      />
      <slot name="toolbar" />
    </div>
    <div class="overflow-auto" :style="{ maxHeight, overflowAnchor: 'none' }" @scroll.passive="onScroll">
      <table class="min-w-full text-sm">
        <thead class="sticky top-0 z-10 bg-slate-950 text-xs uppercase tracking-wide text-slate-400">
          <tr>
            <th
              v-for="col in columns"
              :key="col.key"
              :style="col.width ? { width: col.width } : undefined"
              :class="[alignClass(col), col.sortable ? 'cursor-pointer select-none' : '']"
              class="px-4 py-2.5 font-medium"
              :aria-sort="sortKey === col.key ? (sortDir === 'asc' ? 'ascending' : 'descending') : undefined"
              @click="toggleSort(col)"
            >
              {{ col.label }}<span v-if="sortKey === col.key">{{ sortDir === 'asc' ? ' ↑' : ' ↓' }}</span>
            </th>
            <th v-if="$slots.actions" class="px-4 py-2.5 text-right font-medium">Actions</th>
          </tr>
        </thead>
        <tbody class="divide-y divide-slate-800 text-slate-200">
          <tr
            v-for="row in visible"
            :key="row[rowKey]"
            :class="clickableRows ? 'cursor-pointer' : ''"
            class="hover:bg-slate-800/50"
            @click="clickableRows && emit('rowClick', row)"
          >
            <td v-for="col in columns" :key="col.key" :class="alignClass(col)" class="px-4 py-2.5">
              <slot :name="`cell-${col.key}`" :row="row" :value="row[col.key]">{{ row[col.key] }}</slot>
            </td>
            <td v-if="$slots.actions" class="px-4 py-2.5 text-right" @click.stop>
              <slot name="actions" :row="row" />
            </td>
          </tr>
          <tr v-if="loading">
            <td :colspan="columns.length + ($slots.actions ? 1 : 0)" class="px-4 py-4 text-center text-slate-500">Loading...</td>
          </tr>
          <tr v-else-if="visible.length === 0">
            <td :colspan="columns.length + ($slots.actions ? 1 : 0)" class="px-4 py-10 text-center text-slate-500">
              <slot name="empty">{{ emptyText }}</slot>
            </td>
          </tr>
        </tbody>
      </table>
    </div>
    <div v-if="mode === 'cursor' && hasMore" class="border-t border-slate-800 px-4 py-2 text-center">
      <button type="button" :disabled="loading" class="text-xs font-medium text-rose-400 hover:text-rose-300 disabled:opacity-50" @click="emit('loadMore', nextCursor)">Load more</button>
    </div>
    <div v-else-if="!isServer && pageCount > 1" class="flex items-center justify-between border-t border-slate-800 px-4 py-2 text-xs text-slate-400">
      <span>Page {{ page }} / {{ pageCount }} · {{ filtered.length }} rows</span>
      <div class="flex gap-2">
        <button type="button" :disabled="page <= 1" class="rounded border border-slate-700 px-2 py-1 disabled:opacity-40" @click="page--">Prev</button>
        <button type="button" :disabled="page >= pageCount" class="rounded border border-slate-700 px-2 py-1 disabled:opacity-40" @click="page++">Next</button>
      </div>
    </div>
  </div>
</template>
