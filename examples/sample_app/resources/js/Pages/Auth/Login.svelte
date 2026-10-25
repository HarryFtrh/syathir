<script>
  let { errors = {}, canResetPassword = true, status = null } = $props();

  let email = $state('');
  let password = $state('');
  let remember = $state(false);
  let submitting = $state(false);

  async function submit(e) {
    e.preventDefault();
    submitting = true;
    try {
      const response = await fetch('/auth/login', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ email, password, remember_me: remember }),
      });
      if (response.ok) {
        window.location.href = '/dashboard';
      } else {
        const data = await response.json().catch(() => ({}));
        alert(data.message || 'Login failed. Please check your credentials.');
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
    <p class="mt-2 text-center text-sm text-slate-400">
      Or <a href="/register" class="font-medium text-rose-500 hover:text-rose-400">create a new account</a>
    </p>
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
            <input
              id="email"
              type="email"
              required
              bind:value={email}
              class="appearance-none block w-full px-3 py-2 border border-slate-700 rounded-lg bg-slate-950 text-slate-100 placeholder-slate-500 focus:outline-none focus:ring-2 focus:ring-rose-500 focus:border-transparent sm:text-sm"
              placeholder="admin@example.com"
            />
          </div>
          {#if errors.email}
            <p class="mt-1 text-xs text-rose-500">{errors.email}</p>
          {/if}
        </div>

        <div>
          <label for="password" class="block text-sm font-medium text-slate-300">Password</label>
          <div class="mt-1">
            <input
              id="password"
              type="password"
              required
              bind:value={password}
              class="appearance-none block w-full px-3 py-2 border border-slate-700 rounded-lg bg-slate-950 text-slate-100 placeholder-slate-500 focus:outline-none focus:ring-2 focus:ring-rose-500 focus:border-transparent sm:text-sm"
            />
          </div>
          {#if errors.password}
            <p class="mt-1 text-xs text-rose-500">{errors.password}</p>
          {/if}
        </div>

        <div class="flex items-center justify-between">
          <div class="flex items-center">
            <input
              id="remember"
              type="checkbox"
              bind:checked={remember}
              class="h-4 w-4 text-rose-600 focus:ring-rose-500 border-slate-700 rounded bg-slate-950"
            />
            <label for="remember" class="ml-2 block text-sm text-slate-400">Remember me</label>
          </div>

          {#if canResetPassword}
            <div class="text-sm">
              <a href="/forgot-password" class="font-medium text-rose-500 hover:text-rose-400">
                Forgot password?
              </a>
            </div>
          {/if}
        </div>

        <div>
          <button
            type="submit"
            disabled={submitting}
            class="w-full flex justify-center py-2.5 px-4 border border-transparent rounded-lg shadow-sm text-sm font-medium text-white bg-rose-600 hover:bg-rose-500 focus:outline-none focus:ring-2 focus:ring-offset-2 focus:ring-rose-500 transition-colors disabled:opacity-50"
          >
            {submitting ? 'Signing in...' : 'Sign in'}
          </button>
        </div>
      </form>
    </div>
  </div>
</div>
