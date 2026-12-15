use std::fs;
use std::path::Path;

use anyhow::Result;

pub(super) fn scaffold_frontend_pages(root: &Path, is_svelte: bool, is_react: bool) -> Result<()> {
    fs::write(
        root.join("postcss.config.js"),
        r#"export default {
  plugins: {
    tailwindcss: {},
    autoprefixer: {},
  },
};
"#,
    )?;

    let res_js = root.join("resources/js");
    let res_pages = res_js.join("Pages");
    let res_css = root.join("resources/css");
    fs::create_dir_all(&res_js)?;
    fs::create_dir_all(&res_pages)?;
    fs::create_dir_all(&res_css)?;

    fs::write(
        res_css.join("app.css"),
        "@tailwind base;\n@tailwind components;\n@tailwind utilities;\n",
    )?;

    if is_svelte {
        fs::write(
            res_js.join("app.js"),
            r#"import { createInertiaApp, router } from '@inertiajs/svelte';
import { mount } from 'svelte';
import '../css/app.css';

function readCookie(name) {
  const match = document.cookie.match(new RegExp('(?:^|; )' + name + '=([^;]*)'));
  return match ? decodeURIComponent(match[1]) : null;
}

router.on('before', event => {
  const token = readCookie('_syathir_csrf');
  if (token) {
    event.detail.visit.headers = {
      ...event.detail.visit.headers,
      'csrf-token': token,
    };
  }
});

createInertiaApp({
  resolve: name => {
    const modulePages = import.meta.glob('../../src/modules/*/pages/**/*.svelte', { eager: true });
    const globalPages = import.meta.glob('./Pages/**/*.svelte', { eager: true });
    const [mod, ...rest] = name.split('/');
    if (rest.length > 0) {
      const modSnake = mod.replace(/([a-z0-9])([A-Z])/g, '$1_$2').toLowerCase();
      const modKey = `../../src/modules/${modSnake}/pages/${rest.join('/')}.svelte`;
      if (modulePages[modKey]) return modulePages[modKey];
    }
    return globalPages[`./Pages/${name}.svelte`];
  },
  setup({ el, App, props }) {
    mount(App, { target: el, props });
  },
});
"#,
        )?;
        super::ui_kit::write_svelte_kit(&res_js)?;

        fs::write(
            res_pages.join("Welcome.svelte"),
            r#"<script>
  let { title = "Syathir Application", message = "Precision in Motion" } = $props();
  let count = $state(0);
</script>

<svelte:head>
  <title>{title}</title>
</svelte:head>

<div class="min-h-screen bg-slate-950 text-slate-100 flex flex-col items-center justify-center p-6 selection:bg-rose-500 selection:text-white">
  <div class="max-w-2xl w-full bg-slate-900 border border-slate-800 rounded-2xl p-8 shadow-2xl space-y-6">
    <div class="flex items-center space-x-3">
      <div class="h-10 w-10 rounded-xl bg-gradient-to-tr from-rose-500 to-orange-400 flex items-center justify-center font-black text-xl text-white shadow-lg shadow-rose-500/20">
        S
      </div>
      <div>
        <h1 class="text-2xl font-bold tracking-tight text-white">{title}</h1>
        <p class="text-xs uppercase tracking-widest text-slate-400 font-semibold">Svelte 5 Runes + Inertia 2.0</p>
      </div>
    </div>

    <p class="text-slate-300 leading-relaxed">
      {message}. High-performance compiled Rust core with zero-cost Svelte client-side reactivity.
    </p>

    <div class="pt-4 border-t border-slate-800 flex items-center justify-between">
      <button
        onclick={() => count++}
        class="px-5 py-2.5 rounded-lg bg-rose-600 hover:bg-rose-500 active:bg-rose-700 text-white font-medium text-sm transition-all duration-150 shadow-lg shadow-rose-600/30"
      >
        Reactive State: Count is {count}
      </button>

      <span class="text-xs text-slate-500 font-mono">
        Zero Virtual DOM Overhead
      </span>
    </div>
  </div>
</div>
"#,
        )?;

        let res_auth = res_pages.join("Auth");
        fs::create_dir_all(&res_auth)?;

        fs::write(
            res_pages.join("Dashboard.svelte"),
            r#"<script>
  let { user = { name: "Developer", email: "admin@example.com" } } = $props();

  function csrfHeaders() {
    const match = document.cookie.match(/(?:^|;\s*)_syathir_csrf=([^;]+)/);
    return match ? { 'csrf-token': decodeURIComponent(match[1]) } : {};
  }

  async function logout() {
    await fetch('/auth/logout', {
      method: 'POST',
      credentials: 'same-origin',
      headers: csrfHeaders(),
    });
    window.location.href = '/login';
  }
</script>

<svelte:head>
  <title>Dashboard — Syathir Application</title>
</svelte:head>

<div class="min-h-screen bg-slate-950 text-slate-100">
  <header class="bg-slate-900 border-b border-slate-800">
    <div class="max-w-7xl mx-auto px-4 sm:px-6 lg:px-8">
      <div class="flex justify-between h-16">
        <div class="flex items-center space-x-3">
          <div class="h-9 w-9 rounded-lg bg-gradient-to-tr from-rose-500 to-orange-400 flex items-center justify-center font-black text-lg text-white shadow-md shadow-rose-500/20">
            S
          </div>
          <span class="font-bold text-lg text-white">Syathir</span>
          <span class="text-xs px-2 py-0.5 rounded bg-rose-500/10 text-rose-400 border border-rose-500/20 font-mono">
            Svelte 5 Runes
          </span>
        </div>
        <div class="flex items-center space-x-4">
          <div class="text-right hidden sm:block">
            <p class="text-sm font-medium text-slate-200">{user.name}</p>
            <p class="text-xs text-slate-500">{user.email}</p>
          </div>
          <button
            onclick={logout}
            class="px-3 py-1.5 rounded-lg border border-slate-700 bg-slate-800 hover:bg-slate-700 text-xs text-slate-300 font-medium transition-colors"
          >
            Log out
          </button>
        </div>
      </div>
    </div>
  </header>

  <main class="max-w-7xl mx-auto py-8 px-4 sm:px-6 lg:px-8 space-y-6">
    <div class="bg-slate-900 border border-slate-800 rounded-2xl p-6 shadow-xl">
      <h1 class="text-xl font-bold text-white mb-2">Welcome back, {user.name}!</h1>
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
        <p class="text-2xl font-bold text-white mt-2">Svelte 5 Runes</p>
        <p class="text-xs text-rose-400 mt-1">Fine-grained reactivity, 0 VDOM</p>
      </div>
      <div class="bg-slate-900 border border-slate-800 rounded-xl p-5">
        <p class="text-xs font-semibold text-slate-400 uppercase tracking-wider">Deployment</p>
        <p class="text-2xl font-bold text-white mt-2">Single Binary</p>
        <p class="text-xs text-amber-400 mt-1">Standalone or behind reverse proxy</p>
      </div>
    </div>
  </main>
</div>
"#,
        )?;

        fs::write(
            res_auth.join("Login.svelte"),
            r#"<script>
  let { errors = {}, canResetPassword = true, status = null } = $props();

  let email = $state('');
  let password = $state('');
  let remember = $state(false);
  let submitting = $state(false);

  async function submit(e) {
    e.preventDefault();
    submitting = true;
    try {
      const match = document.cookie.match(/(?:^|;\s*)_syathir_csrf=([^;]+)/);
      const headers = { 'Content-Type': 'application/json' };
      if (match) headers['csrf-token'] = decodeURIComponent(match[1]);
      const response = await fetch('/auth/login', {
        method: 'POST',
        credentials: 'same-origin',
        headers,
        body: JSON.stringify({ email, password, remember_me: remember }),
      });
      if (response.ok) {
        window.location.href = '/dashboard';
      } else {
        const data = await response.json().catch(() => ({}));
        alert(data.detail || data.error || data.message || 'Login failed.');
      }
    } finally {
      submitting = false;
    }
  }
</script>

<svelte:head>
  <title>Login — Syathir Auth</title>
</svelte:head>

<div class="min-h-screen bg-slate-950 flex flex-col justify-center py-12 sm:px-6 lg:px-8 text-slate-100">
  <div class="sm:mx-auto sm:w-full sm:max-w-md">
    <div class="mx-auto h-12 w-12 rounded-xl bg-gradient-to-tr from-rose-500 to-orange-400 flex items-center justify-center font-black text-2xl text-white shadow-xl shadow-rose-500/20">
      S
    </div>
    <h2 class="mt-6 text-center text-3xl font-extrabold text-white tracking-tight">
      Sign in to your account
    </h2>
  </div>

  <div class="mt-8 sm:mx-auto sm:w-full sm:max-w-md">
    <div class="bg-slate-900 py-8 px-4 shadow-2xl sm:rounded-2xl sm:px-10 border border-slate-800">
      {#if status}
        <div class="mb-4 text-sm font-medium text-emerald-400 bg-emerald-950/50 p-3 rounded-lg border border-emerald-800">
          {status}
        </div>
      {/if}

      <form class="space-y-6" onsubmit={submit}>
        <div>
          <label for="email" class="block text-sm font-medium text-slate-300">Email address</label>
          <div class="mt-1">
            <input id="email" type="email" required bind:value={email} class="appearance-none block w-full px-3 py-2 border border-slate-700 rounded-lg bg-slate-950 text-slate-100 placeholder-slate-500 focus:outline-none focus:ring-2 focus:ring-rose-500 sm:text-sm" />
          </div>
        </div>

        <div>
          <label for="password" class="block text-sm font-medium text-slate-300">Password</label>
          <div class="mt-1">
            <input id="password" type="password" required bind:value={password} class="appearance-none block w-full px-3 py-2 border border-slate-700 rounded-lg bg-slate-950 text-slate-100 placeholder-slate-500 focus:outline-none focus:ring-2 focus:ring-rose-500 sm:text-sm" />
          </div>
        </div>

        <div>
          <button type="submit" disabled={submitting} class="w-full flex justify-center py-2.5 px-4 border border-transparent rounded-lg shadow-sm text-sm font-medium text-white bg-rose-600 hover:bg-rose-500 focus:outline-none focus:ring-2 focus:ring-rose-500 transition-colors disabled:opacity-50">
            {submitting ? 'Signing in...' : 'Sign in'}
          </button>
        </div>
      </form>
    </div>
  </div>
</div>
"#,
        )?;
    } else if is_react {
        let react_app_entry = r#"import React from 'react';
import { createRoot } from 'react-dom/client';
import { createInertiaApp, router } from '@inertiajs/react';
import '../css/app.css';

function readCookie(name: string): string | null {
  const match = document.cookie.match(new RegExp('(?:^|; )' + name + '=([^;]*)'));
  return match ? decodeURIComponent(match[1]) : null;
}

router.on('before', (event) => {
  const token = readCookie('_syathir_csrf');
  if (token) {
    event.detail.visit.headers = {
      ...event.detail.visit.headers,
      'csrf-token': token,
    };
  }
});

createInertiaApp({
  resolve: (name) => {
    const modulePages = import.meta.glob('../../src/modules/*/pages/**/*.tsx', { eager: true });
    const globalPages = import.meta.glob('./Pages/**/*.tsx', { eager: true });
    const [mod, ...rest] = name.split('/');
    if (rest.length > 0) {
      const modSnake = mod.replace(/([a-z0-9])([A-Z])/g, '$1_$2').toLowerCase();
      const modKey = `../../src/modules/${modSnake}/pages/${rest.join('/')}.tsx`;
      if (modulePages[modKey]) return modulePages[modKey];
    }
    return globalPages[`./Pages/${name}.tsx`];
  },
  setup({ el, App, props }) {
    createRoot(el).render(<App {...props} />);
  },
});
"#;
        fs::write(res_js.join("app.tsx"), react_app_entry)?;
        super::ui_kit::write_react_kit(&res_js)?;

        fs::write(
            res_pages.join("Welcome.tsx"),
            r#"import React, { useState } from 'react';
import { Head } from '@inertiajs/react';

interface WelcomeProps {
  title?: string;
  message?: string;
}

export default function Welcome({
  title = 'Syathir Application',
  message = 'Precision in Motion',
}: WelcomeProps) {
  const [count, setCount] = useState(0);

  return (
    <>
      <Head title={title} />
      <div className="min-h-screen bg-slate-950 text-slate-100 flex flex-col items-center justify-center p-6">
        <div className="max-w-2xl w-full bg-slate-900 border border-slate-800 rounded-2xl p-8 shadow-2xl space-y-6">
          <h1 className="text-2xl font-bold tracking-tight text-white">{title}</h1>
          <p className="text-slate-300 leading-relaxed">{message}</p>
          <button
            type="button"
            onClick={() => setCount((c) => c + 1)}
            className="px-5 py-2.5 rounded-lg bg-rose-600 hover:bg-rose-500 text-white font-medium text-sm"
          >
            Reactive State: Count is {count}
          </button>
        </div>
      </div>
    </>
  );
}
"#,
        )?;

        let res_auth = res_pages.join("Auth");
        fs::create_dir_all(&res_auth)?;

        fs::write(
            res_pages.join("Dashboard.tsx"),
            r#"import React from 'react';
import { Head } from '@inertiajs/react';

interface DashboardProps {
  user?: { name: string; email: string };
}

export default function Dashboard({
  user = { name: 'Developer', email: 'admin@example.com' },
}: DashboardProps) {
  return (
    <>
      <Head title="Dashboard — Syathir Application" />
      <div className="min-h-screen bg-slate-950 text-slate-100 p-8">
        <h1 className="text-xl font-bold text-white">Welcome back, {user.name}!</h1>
      </div>
    </>
  );
}
"#,
        )?;

        fs::write(
            res_auth.join("Login.tsx"),
            r#"import React, { useState } from 'react';
import { Head } from '@inertiajs/react';

export default function Login() {
  const [email, setEmail] = useState('');
  const [password, setPassword] = useState('');
  const [submitting, setSubmitting] = useState(false);

  async function handleSubmit(e: React.FormEvent) {
    e.preventDefault();
    setSubmitting(true);
    try {
      const match = document.cookie.match(/(?:^|;\s*)_syathir_csrf=([^;]+)/);
      const headers: Record<string, string> = { 'Content-Type': 'application/json' };
      if (match) headers['csrf-token'] = decodeURIComponent(match[1]);
      const response = await fetch('/auth/login', {
        method: 'POST',
        credentials: 'same-origin',
        headers,
        body: JSON.stringify({ email, password }),
      });
      if (response.ok) {
        window.location.href = '/dashboard';
      } else {
        const data = await response.json().catch(() => ({}));
        alert(data.detail || data.error || data.message || 'Login failed.');
      }
    } finally {
      setSubmitting(false);
    }
  }

  return (
    <>
      <Head title="Login — Syathir Auth" />
      <div className="min-h-screen bg-slate-950 flex flex-col justify-center py-12 sm:px-6 lg:px-8 text-slate-100">
        <form onSubmit={handleSubmit} className="max-w-md mx-auto space-y-6 bg-slate-900 p-8 rounded-2xl border border-slate-800">
          <input
            type="email"
            value={email}
            onChange={(e) => setEmail(e.target.value)}
            placeholder="Email address"
            required
          />
          <input
            type="password"
            value={password}
            onChange={(e) => setPassword(e.target.value)}
            placeholder="Password"
            required
          />
          <button type="submit" disabled={submitting}>
            {submitting ? 'Signing in...' : 'Sign in'}
          </button>
        </form>
      </div>
    </>
  );
}
"#,
        )?;
    } else {
        fs::write(
            res_js.join("app.js"),
            r#"import { createApp, h } from 'vue';
import { createInertiaApp, router } from '@inertiajs/vue3';
import can from './directives/can';
import '../css/app.css';

function readCookie(name) {
  const match = document.cookie.match(new RegExp('(?:^|; )' + name + '=([^;]*)'));
  return match ? decodeURIComponent(match[1]) : null;
}

router.on('before', event => {
  const token = readCookie('_syathir_csrf');
  if (token) {
    event.detail.visit.headers = {
      ...event.detail.visit.headers,
      'csrf-token': token,
    };
  }
});

createInertiaApp({
  resolve: name => {
    const modulePages = import.meta.glob('../../src/modules/*/pages/**/*.vue', { eager: true });
    const globalPages = import.meta.glob('./Pages/**/*.vue', { eager: true });
    const [mod, ...rest] = name.split('/');
    if (rest.length > 0) {
      const modSnake = mod.replace(/([a-z0-9])([A-Z])/g, '$1_$2').toLowerCase();
      const modKey = `../../src/modules/${modSnake}/pages/${rest.join('/')}.vue`;
      if (modulePages[modKey]) return modulePages[modKey];
    }
    return globalPages[`./Pages/${name}.vue`];
  },
  setup({ el, App, props, plugin }) {
    createApp({ render: () => h(App, props) })
      .use(plugin)
      .use(can)
      .mount(el);
  },
});
"#,
        )?;
        super::vue_kit::write_vue_kit(&res_js)?;

        fs::write(
            res_pages.join("Welcome.vue"),
            r#"<script setup>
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
"#,
        )?;

        let res_auth = res_pages.join("Auth");
        fs::create_dir_all(&res_auth)?;

        fs::write(
            res_pages.join("Dashboard.vue"),
            r#"<script setup>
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
"#,
        )?;

        fs::write(
            res_auth.join("Login.vue"),
            r#"<script setup>
import { ref } from 'vue';

defineProps({
  errors: { type: Object, default: () => ({}) },
  canResetPassword: { type: Boolean, default: true },
  status: { type: String, default: null }
});

const email = ref('');
const password = ref('');
const remember = ref(false);
const submitting = ref(false);

async function submit() {
  submitting.value = true;
  try {
    const match = document.cookie.match(/(?:^|;\s*)_syathir_csrf=([^;]+)/);
    const headers = { 'Content-Type': 'application/json' };
    if (match) headers['csrf-token'] = decodeURIComponent(match[1]);
    const response = await fetch('/auth/login', {
      method: 'POST',
      credentials: 'same-origin',
      headers,
      body: JSON.stringify({ email: email.value, password: password.value, remember_me: remember.value }),
    });
    if (response.ok) {
      window.location.href = '/dashboard';
    } else {
      const data = await response.json().catch(() => ({}));
      alert(data.detail || data.error || data.message || 'Login failed.');
    }
  } finally {
    submitting.value = false;
  }
}
</script>

<template>
  <div class="min-h-screen bg-slate-950 flex flex-col justify-center py-12 sm:px-6 lg:px-8 text-slate-100">
    <div class="sm:mx-auto sm:w-full sm:max-w-md">
      <div class="mx-auto h-12 w-12 rounded-xl bg-gradient-to-tr from-rose-500 to-orange-400 flex items-center justify-center font-black text-2xl text-white shadow-xl shadow-rose-500/20">
        S
      </div>
      <h2 class="mt-6 text-center text-3xl font-extrabold text-white tracking-tight">
        Sign in to your account
      </h2>
    </div>

    <div class="mt-8 sm:mx-auto sm:w-full sm:max-w-md">
      <div class="bg-slate-900 py-8 px-4 shadow-2xl sm:rounded-2xl sm:px-10 border border-slate-800">
        <div v-if="status" class="mb-4 text-sm font-medium text-emerald-400 bg-emerald-950/50 p-3 rounded-lg border border-emerald-800">
          {{ status }}
        </div>

        <form class="space-y-6" @submit.prevent="submit">
          <div>
            <label for="email" class="block text-sm font-medium text-slate-300">Email address</label>
            <div class="mt-1">
              <input id="email" v-model="email" type="email" required class="appearance-none block w-full px-3 py-2 border border-slate-700 rounded-lg bg-slate-950 text-slate-100 placeholder-slate-500 focus:outline-none focus:ring-2 focus:ring-rose-500 sm:text-sm" />
            </div>
          </div>

          <div>
            <label for="password" class="block text-sm font-medium text-slate-300">Password</label>
            <div class="mt-1">
              <input id="password" v-model="password" type="password" required class="appearance-none block w-full px-3 py-2 border border-slate-700 rounded-lg bg-slate-950 text-slate-100 placeholder-slate-500 focus:outline-none focus:ring-2 focus:ring-rose-500 sm:text-sm" />
            </div>
          </div>

          <div>
            <button type="submit" :disabled="submitting" class="w-full flex justify-center py-2.5 px-4 border border-transparent rounded-lg shadow-sm text-sm font-medium text-white bg-rose-600 hover:bg-rose-500 focus:outline-none focus:ring-2 focus:ring-rose-500 transition-colors disabled:opacity-50">
              {{ submitting ? 'Signing in...' : 'Sign in' }}
            </button>
          </div>
        </form>
      </div>
    </div>
  </div>
</template>
"#,
        )?;
    }

    Ok(())
}
