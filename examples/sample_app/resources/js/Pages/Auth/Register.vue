<script setup>
import { ref } from 'vue';

const props = defineProps({
  errors: { type: Object, default: () => ({}) }
});

const name = ref('');
const email = ref('');
const password = ref('');
const password_confirmation = ref('');
const submitting = ref(false);

async function submit() {
  if (password.value !== password_confirmation.value) {
    alert('Passwords do not match');
    return;
  }
  submitting.value = true;
  try {
    const response = await fetch('/auth/register', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ name: name.value, email: email.value, password: password.value }),
    });
    if (response.ok) {
      window.location.href = '/dashboard';
    } else {
      const data = await response.json().catch(() => ({}));
      alert(data.message || 'Registration failed.');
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
        Create your account
      </h2>
      <p class="mt-2 text-center text-sm text-slate-400">
        Already have an account? <a href="/login" class="font-medium text-rose-500 hover:text-rose-400">Sign in</a>
      </p>
    </div>

    <div class="mt-8 sm:mx-auto sm:w-full sm:max-w-md">
      <div class="bg-slate-900 py-8 px-4 shadow-2xl sm:rounded-2xl sm:px-10 border border-slate-800">
        <form class="space-y-5" @submit.prevent="submit">
          <div>
            <label for="name" class="block text-sm font-medium text-slate-300">Full Name</label>
            <div class="mt-1">
              <input
                id="name"
                v-model="name"
                type="text"
                required
                class="appearance-none block w-full px-3 py-2 border border-slate-700 rounded-lg bg-slate-950 text-slate-100 placeholder-slate-500 focus:outline-none focus:ring-2 focus:ring-rose-500 focus:border-transparent sm:text-sm"
                placeholder="Syathir Developer"
              />
            </div>
            <p v-if="errors.name" class="mt-1 text-xs text-rose-500">{{ errors.name }}</p>
          </div>

          <div>
            <label for="email" class="block text-sm font-medium text-slate-300">Email address</label>
            <div class="mt-1">
              <input
                id="email"
                v-model="email"
                type="email"
                required
                class="appearance-none block w-full px-3 py-2 border border-slate-700 rounded-lg bg-slate-950 text-slate-100 placeholder-slate-500 focus:outline-none focus:ring-2 focus:ring-rose-500 focus:border-transparent sm:text-sm"
                placeholder="admin@example.com"
              />
            </div>
            <p v-if="errors.email" class="mt-1 text-xs text-rose-500">{{ errors.email }}</p>
          </div>

          <div>
            <label for="password" class="block text-sm font-medium text-slate-300">Password</label>
            <div class="mt-1">
              <input
                id="password"
                v-model="password"
                type="password"
                required
                class="appearance-none block w-full px-3 py-2 border border-slate-700 rounded-lg bg-slate-950 text-slate-100 placeholder-slate-500 focus:outline-none focus:ring-2 focus:ring-rose-500 focus:border-transparent sm:text-sm"
              />
            </div>
            <p v-if="errors.password" class="mt-1 text-xs text-rose-500">{{ errors.password }}</p>
          </div>

          <div>
            <label for="password_confirmation" class="block text-sm font-medium text-slate-300">Confirm Password</label>
            <div class="mt-1">
              <input
                id="password_confirmation"
                v-model="password_confirmation"
                type="password"
                required
                class="appearance-none block w-full px-3 py-2 border border-slate-700 rounded-lg bg-slate-950 text-slate-100 placeholder-slate-500 focus:outline-none focus:ring-2 focus:ring-rose-500 focus:border-transparent sm:text-sm"
              />
            </div>
          </div>

          <div>
            <button
              type="submit"
              :disabled="submitting"
              class="w-full flex justify-center py-2.5 px-4 border border-transparent rounded-lg shadow-sm text-sm font-medium text-white bg-rose-600 hover:bg-rose-500 focus:outline-none focus:ring-2 focus:ring-offset-2 focus:ring-rose-500 transition-colors disabled:opacity-50"
            >
              {{ submitting ? 'Creating account...' : 'Create Account' }}
            </button>
          </div>
        </form>
      </div>
    </div>
  </div>
</template>
