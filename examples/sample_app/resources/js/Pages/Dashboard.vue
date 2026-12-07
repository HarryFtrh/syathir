<script setup>
const props = defineProps({
  user: {
    type: Object,
    default: () => ({ name: "Developer", email: "admin@example.com" })
  }
});

async function logout() {
  await fetch('/auth/logout', { method: 'POST' });
  window.location.href = '/login';
}
</script>

<template>
  <div class="min-h-screen bg-slate-950 text-slate-100">
    <!-- Nav -->
    <header class="bg-slate-900 border-b border-slate-800">
      <div class="max-w-7xl mx-auto px-4 sm:px-6 lg:px-8">
        <div class="flex justify-between h-16">
          <div class="flex items-center space-x-3">
            <div class="h-9 w-9 rounded-lg bg-gradient-to-tr from-rose-500 to-orange-400 flex items-center justify-center font-black text-lg text-white shadow-md shadow-rose-500/20">
              S
            </div>
            <span class="font-bold text-lg text-white">Syathir</span>
            <span class="text-xs px-2 py-0.5 rounded bg-emerald-500/10 text-emerald-400 border border-emerald-500/20 font-mono">
              Vue 3 Composition API
            </span>
          </div>
          <div class="flex items-center space-x-4">
            <div class="text-right hidden sm:block">
              <p class="text-sm font-medium text-slate-200">{{ user.name }}</p>
              <p class="text-xs text-slate-500">{{ user.email }}</p>
            </div>
            <button
              class="px-3 py-1.5 rounded-lg border border-slate-700 bg-slate-800 hover:bg-slate-700 text-xs text-slate-300 font-medium transition-colors"
              @click="logout"
            >
              Log out
            </button>
          </div>
        </div>
      </div>
    </header>

    <!-- Body -->
    <main class="max-w-7xl mx-auto py-8 px-4 sm:px-6 lg:px-8 space-y-6">
      <div class="bg-slate-900 border border-slate-800 rounded-2xl p-6 shadow-xl">
        <h1 class="text-xl font-bold text-white mb-2">Welcome back, {{ user.name }}!</h1>
        <p class="text-sm text-slate-400">
          You are authenticated inside your Syathir full-stack enterprise monolithic application.
        </p>
      </div>

      <!-- Quick stats grid -->
      <div class="grid grid-cols-1 md:grid-cols-3 gap-6">
        <div class="bg-slate-900 border border-slate-800 rounded-xl p-5">
          <p class="text-xs font-semibold text-slate-400 uppercase tracking-wider">HTTP Engine</p>
          <p class="text-2xl font-bold text-white mt-2">Axum 0.7 + Tokio</p>
          <p class="text-xs text-emerald-400 mt-1">Multi-threaded async runtime</p>
        </div>
        <div class="bg-slate-900 border border-slate-800 rounded-xl p-5">
          <p class="text-xs font-semibold text-slate-400 uppercase tracking-wider">Frontend Engine</p>
          <p class="text-2xl font-bold text-white mt-2">Vue 3 SFC</p>
          <p class="text-xs text-emerald-400 mt-1">Composition API + Script Setup</p>
        </div>
        <div class="bg-slate-900 border border-slate-800 rounded-xl p-5">
          <p class="text-xs font-semibold text-slate-400 uppercase tracking-wider">Reverse Proxy & TLS</p>
          <p class="text-2xl font-bold text-white mt-2">Cloudflare Pingora</p>
          <p class="text-xs text-amber-400 mt-1">Shared Webroot ACME zero-downtime</p>
        </div>
      </div>

      <!-- DevTools / Inspector shortcut -->
      <div class="bg-gradient-to-r from-slate-900 to-slate-800/80 border border-slate-700/60 rounded-xl p-6 flex flex-col sm:flex-row items-center justify-between gap-4">
        <div>
          <h3 class="text-base font-semibold text-white">Syathir Inspector DevTools</h3>
          <p class="text-xs text-slate-400 mt-1">
            Inspect real-time HTTP requests, memory RSS, query latency, and system health.
          </p>
        </div>
        <a
          href="/__syathir/inspector"
          target="_blank"
          class="px-4 py-2 rounded-lg bg-rose-600 hover:bg-rose-500 text-white font-medium text-xs shadow-lg shadow-rose-600/20 whitespace-nowrap transition-colors"
        >
          Open Inspector Dashboard &rarr;
        </a>
      </div>
    </main>
  </div>
</template>
