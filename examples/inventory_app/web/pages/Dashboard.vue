<script setup>
defineProps({
  user: {
    type: Object,
    default: () => ({ name: "Developer", email: "admin@example.com" })
  }
});

async function logout() {
  const match = document.cookie.match(/(?:^|;\s*)_syathir_csrf=([^;]+)/);
  const headers = match ? { 'csrf-token': decodeURIComponent(match[1]) } : {};
  await fetch('/auth/logout', { method: 'POST', credentials: 'same-origin', headers });
  window.location.href = '/login';
}
</script>

<template>
  <div class="min-h-screen bg-slate-950 text-slate-100">
    <header class="bg-slate-900 border-b border-slate-800">
      <div class="max-w-7xl mx-auto px-4 sm:px-6 lg:px-8">
        <div class="flex justify-between h-16">
          <div class="flex items-center space-x-3">
            <div class="h-9 w-9 rounded-lg bg-gradient-to-tr from-rose-500 to-orange-400 flex items-center justify-center font-black text-lg text-white shadow-md shadow-rose-500/20">
              S
            </div>
            <span class="font-bold text-lg text-white">Syathir</span>
            <span class="text-xs px-2 py-0.5 rounded bg-emerald-500/10 text-emerald-400 border border-emerald-500/20 font-mono">
              Vue 3 SFC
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

    <main class="max-w-7xl mx-auto py-8 px-4 sm:px-6 lg:px-8 space-y-6">
      <div class="bg-slate-900 border border-slate-800 rounded-2xl p-6 shadow-xl">
        <h1 class="text-xl font-bold text-white mb-2">Welcome back, {{ user.name }}!</h1>
        <p class="text-sm text-slate-400">
          You are authenticated inside your Syathir full-stack modular monolith application.
        </p>
      </div>

      <div class="grid grid-cols-1 md:grid-cols-3 gap-6">
        <div class="bg-slate-900 border border-slate-800 rounded-xl p-5">
          <p class="text-xs font-semibold text-slate-400 uppercase tracking-wider">HTTP Engine</p>
          <p class="text-2xl font-bold text-white mt-2">Axum 0.8 + Tokio</p>
          <p class="text-xs text-emerald-400 mt-1">Multi-threaded async runtime</p>
        </div>
        <div class="bg-slate-900 border border-slate-800 rounded-xl p-5">
          <p class="text-xs font-semibold text-slate-400 uppercase tracking-wider">Frontend Engine</p>
          <p class="text-2xl font-bold text-white mt-2">Vue 3 SFC</p>
          <p class="text-xs text-emerald-400 mt-1">Composition API + Script Setup</p>
        </div>
        <div class="bg-slate-900 border border-slate-800 rounded-xl p-5">
          <p class="text-xs font-semibold text-slate-400 uppercase tracking-wider">Deployment</p>
          <p class="text-2xl font-bold text-white mt-2">Single Binary</p>
          <p class="text-xs text-amber-400 mt-1">Standalone or behind reverse proxy</p>
        </div>
      </div>
    </main>
  </div>
</template>
