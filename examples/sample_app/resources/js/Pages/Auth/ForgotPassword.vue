<script setup>
import { ref } from 'vue';

const props = defineProps({
  status: { type: String, default: null },
  errors: { type: Object, default: () => ({}) }
});

const email = ref('');
const submitting = ref(false);

async function submit() {
  submitting.value = true;
  try {
    const response = await fetch('/auth/forgot-password', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ email: email.value }),
    });
    const data = await response.json().catch(() => ({}));
    if (response.ok) {
      alert(data.message || 'Password reset link sent to your email.');
    } else {
      alert(data.message || 'Unable to send password reset link.');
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
        Reset your password
      </h2>
      <p class="mt-2 text-center text-sm text-slate-400">
        Remember your password? <a href="/login" class="font-medium text-rose-500 hover:text-rose-400">Sign in</a>
      </p>
    </div>

    <div class="mt-8 sm:mx-auto sm:w-full sm:max-w-md">
      <div class="bg-slate-900 py-8 px-4 shadow-2xl sm:rounded-2xl sm:px-10 border border-slate-800">
        <p class="mb-4 text-sm text-slate-400 leading-relaxed">
          Forgot your password? No problem. Just let us know your email address and we will email you a password reset link.
        </p>

        <div v-if="status" class="mb-4 text-sm font-medium text-emerald-400 bg-emerald-950/50 p-3 rounded-lg border border-emerald-800">
          {{ status }}
        </div>

        <form class="space-y-6" @submit.prevent="submit">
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
            <button
              type="submit"
              :disabled="submitting"
              class="w-full flex justify-center py-2.5 px-4 border border-transparent rounded-lg shadow-sm text-sm font-medium text-white bg-rose-600 hover:bg-rose-500 focus:outline-none focus:ring-2 focus:ring-offset-2 focus:ring-rose-500 transition-colors disabled:opacity-50"
            >
              {{ submitting ? 'Sending link...' : 'Email Password Reset Link' }}
            </button>
          </div>
        </form>
      </div>
    </div>
  </div>
</template>
