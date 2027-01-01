use std::fs;
use std::path::Path;

use anyhow::Result;

pub(super) fn write_react_kit(res_js: &Path) -> Result<()> {
    let comp_dir = res_js.join("components");
    let hooks_dir = res_js.join("hooks");
    fs::create_dir_all(&comp_dir)?;
    fs::create_dir_all(&hooks_dir)?;

    fs::write(
        hooks_dir.join("useAbility.ts"),
        r"import { usePage } from '@inertiajs/react';

export interface AbilityRule {
  action: string;
  subject: string;
  inverted?: boolean;
}

export function parsePermissionStrings(permissions: string[]): AbilityRule[] {
  const rules: AbilityRule[] = [];
  for (const raw of permissions) {
    const s = String(raw ?? '').trim();
    if (!s) continue;
    const inverted = s.startsWith('!');
    const body = inverted ? s.slice(1) : s;
    if (body === '*') {
      rules.push({ action: '*', subject: '*', inverted });
    } else if (body.includes(':')) {
      const idx = body.indexOf(':');
      const subject = body.slice(0, idx);
      const action = body.slice(idx + 1);
      rules.push({ action, subject, inverted });
    }
  }
  return rules;
}

export function canAccess(rules: AbilityRule[], action: string, subject: string): boolean {
  let allowed = false;
  for (const rule of rules) {
    const actionMatch = rule.action === 'manage' || rule.action === '*' || rule.action === action;
    const subjectMatch = rule.subject === 'all' || rule.subject === '*' || rule.subject === subject;
    if (actionMatch && subjectMatch) {
      if (rule.inverted) return false;
      allowed = true;
    }
  }
  return allowed;
}

export function useAbility() {
  const page = usePage<{
    auth?: { abilities?: AbilityRule[]; permissions?: string[] };
    permissions?: string[];
  }>();
  const abilityRules = Array.isArray(page.props?.auth?.abilities) ? page.props.auth.abilities : [];
  const rawPerms = page.props?.auth?.permissions ?? page.props?.permissions ?? [];
  const permRules = Array.isArray(rawPerms) ? parsePermissionStrings(rawPerms) : [];
  const rules = [...abilityRules, ...permRules];
  return {
    rules,
    can: (action: string, subject: string) => canAccess(rules, action, subject),
    cannot: (action: string, subject: string) => !canAccess(rules, action, subject),
  };
}
",
    )?;

    fs::write(
        comp_dir.join("Can.tsx"),
        r"import React from 'react';
import { useAbility } from '../hooks/useAbility';

interface CanProps {
  action: string;
  subject: string;
  fallback?: React.ReactNode;
  children: React.ReactNode;
}

export function Can({ action, subject, fallback = null, children }: CanProps) {
  const { can } = useAbility();
  return <>{can(action, subject) ? children : fallback}</>;
}
",
    )?;

    fs::write(
        comp_dir.join("Modal.tsx"),
        r#"import React, { useEffect } from 'react';

interface ModalProps {
  open: boolean;
  title?: string;
  onClose: () => void;
  children: React.ReactNode;
}

export function Modal({ open, title, onClose, children }: ModalProps) {
  useEffect(() => {
    if (!open) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') onClose();
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [open, onClose]);

  if (!open) return null;

  return (
    <div
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/60 p-4"
      role="dialog"
      aria-modal="true"
      onClick={onClose}
    >
      <div
        className="flex max-h-[90dvh] w-full max-w-lg flex-col overflow-hidden rounded-2xl border border-white/[0.1] bg-[#0a0d16] text-zinc-100 shadow-2xl"
        onClick={(e) => e.stopPropagation()}
      >
        <div className="flex shrink-0 items-center justify-between border-b border-white/[0.08] px-5 py-4">
          {title && <h2 className="text-base font-semibold text-white">{title}</h2>}
          <button
            type="button"
            onClick={onClose}
            className="rounded-lg px-2 py-1 text-zinc-400 transition-colors hover:bg-white/[0.08] hover:text-white"
            aria-label="Close"
          >
            ✕
          </button>
        </div>
        <div className="min-h-0 flex-1 overflow-y-auto px-5 py-4">{children}</div>
      </div>
    </div>
  );
}
"#,
    )?;

    fs::write(
        comp_dir.join("DataTable.tsx"),
        r#"import React, { useMemo, useState } from 'react';

export interface Column<T> {
  key: keyof T | string;
  label: string;
  sortable?: boolean;
  render?: (row: T) => React.ReactNode;
}

interface DataTableProps<T extends Record<string, unknown>> {
  columns: Column<T>[];
  rows: T[];
  searchKey?: keyof T;
  emptyText?: string;
}

export function DataTable<T extends Record<string, unknown>>({
  columns,
  rows,
  searchKey,
  emptyText = 'No records found.',
}: DataTableProps<T>) {
  const [query, setQuery] = useState('');
  const [sortKey, setSortKey] = useState<string | null>(null);
  const [sortAsc, setSortAsc] = useState(true);

  const filtered = useMemo(() => {
    let list = rows;
    if (query.trim() && searchKey) {
      const q = query.toLowerCase();
      list = list.filter((r) => String(r[searchKey] ?? '').toLowerCase().includes(q));
    }
    if (sortKey) {
      list = [...list].sort((a, b) => {
        const av = String(a[sortKey] ?? '');
        const bv = String(b[sortKey] ?? '');
        return sortAsc
          ? av.localeCompare(bv, undefined, { numeric: true })
          : bv.localeCompare(av, undefined, { numeric: true });
      });
    }
    return list;
  }, [rows, query, searchKey, sortKey, sortAsc]);

  const toggleSort = (key: string) => {
    if (sortKey === key) setSortAsc((v) => !v);
    else {
      setSortKey(key);
      setSortAsc(true);
    }
  };

  return (
    <div className="space-y-3">
      {searchKey && (
        <input
          type="search"
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          placeholder="Search..."
          className="w-full max-w-xs rounded-xl border border-white/[0.12] bg-black/45 px-3.5 py-2 text-sm text-zinc-100 placeholder-zinc-500 focus:border-amber-400/60 focus:outline-none focus:ring-2 focus:ring-amber-400/20"
        />
      )}
      <div className="overflow-x-auto rounded-2xl border border-white/[0.08] bg-white/[0.02]">
        <table className="min-w-full divide-y divide-white/[0.08] text-left text-sm">
          <thead className="bg-black/40 text-xs uppercase tracking-wider text-zinc-400">
            <tr>
              {columns.map((col) => (
                <th
                  key={String(col.key)}
                  className={`whitespace-nowrap px-4 py-3 ${col.sortable ? 'cursor-pointer select-none hover:text-amber-200' : ''}`}
                  onClick={() => col.sortable && toggleSort(String(col.key))}
                >
                  {col.label}
                  {sortKey === String(col.key) ? (sortAsc ? ' ▲' : ' ▼') : ''}
                </th>
              ))}
            </tr>
          </thead>
          <tbody className="divide-y divide-white/[0.06] text-zinc-200">
            {filtered.length === 0 ? (
              <tr>
                <td colSpan={columns.length} className="px-4 py-8 text-center text-zinc-500">
                  {emptyText}
                </td>
              </tr>
            ) : (
              filtered.map((row, idx) => (
                <tr key={String(row.id ?? idx)} className="transition-colors hover:bg-white/[0.03]">
                  {columns.map((col) => (
                    <td key={String(col.key)} className="px-4 py-3">
                      {col.render ? col.render(row) : String(row[String(col.key)] ?? '')}
                    </td>
                  ))}
                </tr>
              ))
            )}
          </tbody>
        </table>
      </div>
    </div>
  );
}
"#,
    )?;

    Ok(())
}

pub(super) fn write_svelte_kit(res_js: &Path) -> Result<()> {
    let comp_dir = res_js.join("components");
    let lib_dir = res_js.join("lib");
    fs::create_dir_all(&comp_dir)?;
    fs::create_dir_all(&lib_dir)?;

    fs::write(
        lib_dir.join("ability.js"),
        r"export function canAccess(rules = [], action, subject) {
  let allowed = false;
  for (const rule of rules) {
    const actionMatch = rule.action === 'manage' || rule.action === '*' || rule.action === action;
    const subjectMatch = rule.subject === 'all' || rule.subject === '*' || rule.subject === subject;
    if (actionMatch && subjectMatch) {
      if (rule.inverted) return false;
      allowed = true;
    }
  }
  return allowed;
}
",
    )?;

    fs::write(
        comp_dir.join("Can.svelte"),
        r"<script>
  import { canAccess } from '../lib/ability.js';
  let { rules = [], action, subject, children, fallback } = $props();
  let allowed = $derived(canAccess(rules, action, subject));
</script>

{#if allowed}
  {@render children?.()}
{:else}
  {@render fallback?.()}
{/if}
",
    )?;

    fs::write(
        comp_dir.join("Modal.svelte"),
        r#"<script>
  let { open = false, title = '', onclose = () => {}, children } = $props();

  function handleKeydown(e) {
    if (open && e.key === 'Escape') onclose();
  }
</script>

<svelte:window onkeydown={handleKeydown} />

{#if open}
  <div
    class="fixed inset-0 z-50 flex items-center justify-center bg-black/70 p-4 backdrop-blur-sm"
    role="dialog"
    aria-modal="true"
    tabindex="-1"
    onclick={(e) => e.target === e.currentTarget && onclose()}
    onkeydown={(e) => e.key === 'Escape' && onclose()}
  >
    <div
      class="flex max-h-[90dvh] w-full max-w-lg flex-col overflow-hidden rounded-2xl border border-white/[0.1] bg-[#0a0d16] text-zinc-100 shadow-2xl"
    >
      <div class="flex shrink-0 items-center justify-between border-b border-white/[0.08] px-5 py-4">
        {#if title}
          <h2 class="text-base font-semibold text-white">{title}</h2>
        {/if}
        <button
          type="button"
          onclick={onclose}
          class="rounded-lg px-2 py-1 text-zinc-400 transition-colors hover:bg-white/[0.08] hover:text-white"
          aria-label="Close"
        >
          ✕
        </button>
      </div>
      <div class="min-h-0 flex-1 overflow-y-auto px-5 py-4">{@render children?.()}</div>
    </div>
  </div>
{/if}
"#,
    )?;

    fs::write(
        comp_dir.join("DataTable.svelte"),
        r#"<script>
  let { columns = [], rows = [], searchKey = '', emptyText = 'No records found.' } = $props();
  let query = $state('');
  let sortKey = $state('');
  let sortAsc = $state(true);

  let filtered = $derived.by(() => {
    let list = rows;
    if (query.trim() && searchKey) {
      const q = query.toLowerCase();
      list = list.filter((r) => String(r[searchKey] ?? '').toLowerCase().includes(q));
    }
    if (sortKey) {
      list = [...list].sort((a, b) => {
        const av = String(a[sortKey] ?? '');
        const bv = String(b[sortKey] ?? '');
        return sortAsc
          ? av.localeCompare(bv, undefined, { numeric: true })
          : bv.localeCompare(av, undefined, { numeric: true });
      });
    }
    return list;
  });

  function toggleSort(key) {
    if (sortKey === key) sortAsc = !sortAsc;
    else {
      sortKey = key;
      sortAsc = true;
    }
  }
</script>

<div class="space-y-3">
  {#if searchKey}
    <input
      type="search"
      bind:value={query}
      placeholder="Search..."
      class="w-full max-w-xs rounded-xl border border-white/[0.12] bg-black/45 px-3.5 py-2 text-sm text-zinc-100 placeholder-zinc-500 focus:border-amber-400/60 focus:outline-none focus:ring-2 focus:ring-amber-400/20"
    />
  {/if}
  <div class="overflow-x-auto rounded-2xl border border-white/[0.08] bg-white/[0.02]">
    <table class="min-w-full divide-y divide-white/[0.08] text-left text-sm">
      <thead class="bg-black/40 text-xs uppercase tracking-wider text-zinc-400">
        <tr>
          {#each columns as col (col.key)}
            <th
              class="whitespace-nowrap px-4 py-3 {col.sortable ? 'cursor-pointer select-none hover:text-amber-200' : ''}"
              onclick={() => col.sortable && toggleSort(col.key)}
            >
              {col.label}{sortKey === col.key ? (sortAsc ? ' ▲' : ' ▼') : ''}
            </th>
          {/each}
        </tr>
      </thead>
      <tbody class="divide-y divide-white/[0.06] text-zinc-200">
        {#if filtered.length === 0}
          <tr>
            <td colspan={columns.length} class="px-4 py-8 text-center text-zinc-500">{emptyText}</td>
          </tr>
        {:else}
          {#each filtered as row, rowIdx (row.id ?? rowIdx)}
            <tr class="transition-colors hover:bg-white/[0.03]">
              {#each columns as col (col.key)}
                <td class="px-4 py-3">{row[col.key] ?? ''}</td>
              {/each}
            </tr>
          {/each}
        {/if}
      </tbody>
    </table>
  </div>
</div>
"#,
    )?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_react_and_svelte_ui_kits() {
        let dir = tempfile::tempdir().unwrap();
        let react_root = dir.path().join("react");
        let svelte_root = dir.path().join("svelte");
        write_react_kit(&react_root).unwrap();
        write_svelte_kit(&svelte_root).unwrap();

        assert!(react_root.join("components/DataTable.tsx").is_file());
        assert!(react_root.join("components/Modal.tsx").is_file());
        assert!(react_root.join("components/Can.tsx").is_file());
        assert!(react_root.join("hooks/useAbility.ts").is_file());

        assert!(svelte_root.join("components/DataTable.svelte").is_file());
        assert!(svelte_root.join("components/Modal.svelte").is_file());
        assert!(svelte_root.join("components/Can.svelte").is_file());
        assert!(svelte_root.join("lib/ability.js").is_file());
    }
}
