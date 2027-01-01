<script setup lang="ts">
import { ref } from 'vue';
import { Head, Link } from '@inertiajs/vue3';

withDefaults(
  defineProps<{
    user?: {
      id?: number;
      name: string;
      email: string;
      role?: string;
    };
  }>(),
  {
    user: () => ({ name: 'Developer', email: 'admin@example.com', role: 'Admin' }),
  }
);

const loggingOut = ref(false);
const logoutError = ref('');

async function logout() {
  loggingOut.value = true;
  logoutError.value = '';
  try {
    const match = document.cookie.match(/(?:^|;\s*)_syathir_csrf=([^;]+)/);
    const headers: Record<string, string> = match
      ? { 'csrf-token': decodeURIComponent(match[1]) }
      : {};
    const response = await fetch('/auth/logout', {
      method: 'POST',
      credentials: 'same-origin',
      headers,
    });
    if (response.ok) {
      window.location.href = '/login';
    } else {
      const data = await response.json().catch(() => ({}));
      logoutError.value = data.detail || data.error || data.message || 'Sign out failed.';
    }
  } catch {
    logoutError.value = 'Unable to reach the server to sign out.';
  } finally {
    loggingOut.value = false;
  }
}
</script>

<template>
  <Head title="Dashboard — Syathir" />

  <div
    class="relative min-h-dvh overflow-x-hidden bg-[#040509] text-zinc-100 antialiased selection:bg-amber-400/25 selection:text-amber-200"
  >
    <div class="pointer-events-none fixed inset-0">
      <div class="absolute inset-0 bg-[radial-gradient(ellipse_at_top,_#0c1428_0%,_#040509_62%)]" />
    </div>

    <header class="relative z-10 border-b border-white/[0.08] bg-black/35 backdrop-blur-xl">
      <div class="mx-auto flex h-16 max-w-6xl items-center justify-between px-4 sm:px-6 lg:px-8">
        <Link href="/" class="flex items-center gap-3">
          <div
            class="flex h-9 w-9 items-center justify-center rounded-xl border border-amber-400/25 bg-amber-500/10 text-amber-300 shadow-[0_0_24px_-6px_rgba(245,158,11,0.45)]"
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
          <span class="text-sm font-semibold tracking-tight text-white">Syathir</span>
          <span
            class="hidden rounded-full border border-amber-400/20 bg-amber-400/10 px-2.5 py-0.5 font-mono text-[10px] uppercase tracking-wider text-amber-300 sm:inline-block"
          >
            Vue 3 · Inertia
          </span>
        </Link>

        <div class="flex items-center gap-4">
          <div class="hidden text-right sm:block">
            <p class="text-xs font-medium text-zinc-100">{{ user.name }}</p>
            <p class="font-mono text-[11px] text-zinc-400">{{ user.email }}</p>
          </div>
          <button
            type="button"
            :disabled="loggingOut"
            class="cursor-pointer rounded-full border border-white/[0.14] bg-white/[0.04] px-3.5 py-1.5 text-xs font-medium text-zinc-200 backdrop-blur-md transition-all duration-300 hover:border-amber-300/35 hover:bg-white/[0.09] hover:text-amber-100 focus:outline-none focus-visible:ring-1 focus-visible:ring-amber-300/60 disabled:opacity-50"
            @click="logout"
          >
            {{ loggingOut ? 'Signing out…' : 'Sign out' }}
          </button>
        </div>
      </div>
    </header>

    <main class="relative z-10 mx-auto max-w-6xl space-y-5 px-4 py-6 sm:space-y-6 sm:px-6 sm:py-8 lg:px-8">
      <div
        v-if="logoutError"
        role="alert"
        class="rounded-xl border border-rose-400/30 bg-rose-500/10 px-4 py-3 text-xs font-medium text-rose-200"
      >
        {{ logoutError }}
      </div>
      <section
        class="rounded-2xl border border-white/[0.09] bg-white/[0.03] p-7 shadow-[0_20px_50px_-24px_rgba(0,0,0,0.75),inset_0_1px_0_rgba(255,255,255,0.07)] backdrop-blur-xl"
      >
        <div class="flex flex-wrap items-center justify-between gap-4">
          <div>
            <p class="font-mono text-[11px] uppercase tracking-[0.2em] text-amber-400/90">
              Authenticated Workspace
            </p>
            <h1
              class="mt-2 bg-gradient-to-b from-white via-zinc-100 to-amber-100/80 bg-clip-text text-2xl font-bold tracking-tight text-transparent sm:text-3xl"
            >
              Welcome back, {{ user.name }}.
            </h1>
            <p class="mt-1.5 text-sm text-zinc-400">
              Your Syathir modular monolith is running with Argon2id sessions, CSRF protection, and
              fail-closed RLS.
            </p>
          </div>
          <span
            v-if="user.role"
            class="rounded-full border border-amber-400/25 bg-amber-500/10 px-3 py-1 font-mono text-xs text-amber-200"
          >
            Role · {{ user.role }}
          </span>
        </div>
      </section>

      <section class="grid grid-cols-1 gap-5 md:grid-cols-3">
        <div
          class="rounded-2xl border border-white/[0.08] bg-white/[0.025] p-6 backdrop-blur-md transition-colors hover:border-amber-400/25"
        >
          <p class="font-mono text-[11px] uppercase tracking-wider text-zinc-400">HTTP Runtime</p>
          <p class="mt-2.5 text-xl font-semibold text-white">Axum 0.8 + Tokio</p>
          <p class="mt-1 text-xs text-zinc-400">Compiled Rust binary with zero GC pauses.</p>
        </div>

        <div
          class="rounded-2xl border border-white/[0.08] bg-white/[0.025] p-6 backdrop-blur-md transition-colors hover:border-amber-400/25"
        >
          <p class="font-mono text-[11px] uppercase tracking-wider text-zinc-400">Data Isolation</p>
          <p class="mt-2.5 text-xl font-semibold text-white">Fail-Closed RLS</p>
          <p class="mt-1 text-xs text-zinc-400">PostgreSQL tenant policies enforced per query.</p>
        </div>

        <div
          class="rounded-2xl border border-white/[0.08] bg-white/[0.025] p-6 backdrop-blur-md transition-colors hover:border-amber-400/25"
        >
          <p class="font-mono text-[11px] uppercase tracking-wider text-zinc-400">Next Step</p>
          <p class="mt-2.5 font-mono text-sm font-semibold text-amber-300">
            syathir schema generate
          </p>
          <p class="mt-1 text-xs text-zinc-400">
            Edit <code class="text-zinc-200">schema.syathir</code> to scaffold modules &amp; UI.
          </p>
        </div>
      </section>
    </main>
  </div>
</template>
