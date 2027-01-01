use std::fs;
use std::path::Path;

use anyhow::Result;

const USE_ABILITY_JS: &str = r"import { computed } from 'vue';
import { usePage } from '@inertiajs/vue3';

export function readPermissions(page) {
  const props = page?.props ?? {};
  const out = [];
  const list = props.auth?.permissions ?? props.permissions ?? [];
  if (Array.isArray(list)) {
    for (const p of list) out.push(String(p));
  }
  const abilities = props.auth?.abilities ?? props.abilities ?? [];
  if (Array.isArray(abilities)) {
    for (const rule of abilities) {
      if (!rule || typeof rule !== 'object') continue;
      const action = rule.action === 'manage' ? '*' : String(rule.action ?? '');
      const subject = rule.subject === 'all' ? '*' : String(rule.subject ?? '');
      if (!action || !subject) continue;
      const perm = action === '*' && subject === '*' ? '*' : `${subject}:${action}`;
      out.push(rule.inverted ? `!${perm}` : perm);
    }
  }
  return out;
}

function matches(granted, wanted) {
  if (granted === '*' || granted === wanted) return true;
  if (granted.endsWith(':*')) return wanted.startsWith(granted.slice(0, -1));
  if (granted.startsWith('*:')) return wanted.endsWith(granted.slice(1));
  return false;
}

export function checkPermission(permissions, wanted) {
  const denied = permissions.filter((p) => p.startsWith('!')).map((p) => p.slice(1));
  if (denied.some((d) => matches(d, wanted))) return false;
  return permissions.some((p) => !p.startsWith('!') && matches(p, wanted));
}

export function normalizePermission(actionOrPerm, subject) {
  if (Array.isArray(actionOrPerm)) return `${actionOrPerm[1]}:${actionOrPerm[0]}`;
  return subject ? `${subject}:${actionOrPerm}` : String(actionOrPerm ?? '');
}

export function canFromPage(page, actionOrPerm, subject) {
  const wanted = normalizePermission(actionOrPerm, subject);
  return wanted !== '' && checkPermission(readPermissions(page), wanted);
}

export function useAbility() {
  let page = null;
  try {
    page = usePage();
  } catch {
    page = null;
  }
  const permissions = computed(() => readPermissions(page));
  const can = (actionOrPerm, subject) => {
    const wanted = normalizePermission(actionOrPerm, subject);
    return wanted !== '' && checkPermission(permissions.value, wanted);
  };
  const cannot = (actionOrPerm, subject) => !can(actionOrPerm, subject);
  const canAccessNav = (item) => {
    if (item?.permission) return can(item.permission);
    if (item?.subject) return can(item.action ?? 'read', item.subject);
    return true;
  };
  return { permissions, can, cannot, canAccessNav };
}
";

const CAN_DIRECTIVE_JS: &str = r#"import { canFromPage } from '../composables/useAbility';

// Note: Prefer `const { can } = useAbility()` with `v-if="can('delete', 'product')"` in Vue 3
// so unauthorized elements are not mounted into the DOM at all. This directive reads
// `binding.instance?.$page` safely outside `setup()` for quick show/hide UX.
function apply(el, binding) {
  const value = binding.value;
  const page = binding.instance?.$page;
  const allowed = Array.isArray(value)
    ? canFromPage(page, value)
    : typeof value === 'string' && canFromPage(page, value);
  if (allowed) {
    el.style.removeProperty('display');
    el.removeAttribute('aria-hidden');
  } else {
    el.style.display = 'none';
    el.setAttribute('aria-hidden', 'true');
  }
}

export const vCan = { mounted: apply, updated: apply };

export default {
  install(app) {
    app.directive('can', vCan);
    app.config.globalProperties.$can = function (perm, subject) {
      return canFromPage(this?.$page, perm, subject);
    };
  },
};
"#;

const VMODAL_VUE: &str = r#"<script setup>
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
"#;

const VDATATABLE_VUE: &str = r#"<script setup>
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
"#;

pub(super) fn write_vue_kit(res_js: &Path) -> Result<()> {
    let files = [
        ("composables/useAbility.js", USE_ABILITY_JS),
        ("directives/can.js", CAN_DIRECTIVE_JS),
        ("components/VModal.vue", VMODAL_VUE),
        ("components/VDataTable.vue", VDATATABLE_VUE),
    ];
    for (rel, content) in files {
        let target = res_js.join(rel);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        if !target.exists() {
            fs::write(target, content)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_vue_kit_without_overwriting() {
        let dir = std::env::temp_dir().join(format!("syathir_vue_kit_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("components")).unwrap();
        fs::write(dir.join("components/VModal.vue"), "custom").unwrap();
        write_vue_kit(&dir).unwrap();
        assert_eq!(
            fs::read_to_string(dir.join("components/VModal.vue")).unwrap(),
            "custom"
        );
        let table = fs::read_to_string(dir.join("components/VDataTable.vue")).unwrap();
        assert!(table.contains("overflowAnchor: 'none'"));
        assert!(table.contains("sticky top-0"));
        assert!(table.contains("emit('loadMore', nextCursor)"));
        let ability = fs::read_to_string(dir.join("composables/useAbility.js")).unwrap();
        assert!(ability.contains("startsWith('!')"));
        assert!(fs::read_to_string(dir.join("directives/can.js"))
            .unwrap()
            .contains("app.directive('can', vCan)"));
        let _ = fs::remove_dir_all(&dir);
    }
}
