<script setup>
import { ref } from 'vue';
import { Head } from '@inertiajs/vue3';

defineProps({
  title: {
    type: String,
    default: 'Syathir Application',
  },
  message: {
    type: String,
    default: 'Precision in Motion',
  },
});

const count = ref(0);
</script>

<template>
  <Head :title="title" />

  <div class="min-h-screen bg-slate-950 text-slate-100 flex flex-col items-center justify-center p-6 selection:bg-rose-500 selection:text-white">
    <div class="max-w-2xl w-full bg-slate-900 border border-slate-800 rounded-2xl p-8 shadow-2xl space-y-6">
      <div class="flex items-center space-x-3">
        <div class="h-10 w-10 rounded-xl bg-gradient-to-tr from-rose-500 to-orange-400 flex items-center justify-center font-black text-xl text-white shadow-lg shadow-rose-500/20">
          S
        </div>
        <div>
          <h1 class="text-2xl font-bold tracking-tight text-white">{{ title }}</h1>
          <p class="text-xs uppercase tracking-widest text-slate-400 font-semibold">Vue 3 SFC + Inertia 2.0</p>
        </div>
      </div>

      <p class="text-slate-300 leading-relaxed">
        {{ message }}. Running on high-performance Tokio + Axum + Syathir ORM (sqlx) with Inertia 2.0 protocol.
      </p>

      <div class="pt-4 border-t border-slate-800 flex items-center justify-between">
        <button
          @click="count++"
          class="px-5 py-2.5 rounded-lg bg-rose-600 hover:bg-rose-500 active:bg-rose-700 text-white font-medium text-sm transition-all duration-150 shadow-lg shadow-rose-600/30"
        >
          Reactive State: Count is {{ count }}
        </button>

        <span class="text-xs text-slate-500 font-mono">
          Single-File Component
        </span>
      </div>
    </div>
  </div>
</template>
