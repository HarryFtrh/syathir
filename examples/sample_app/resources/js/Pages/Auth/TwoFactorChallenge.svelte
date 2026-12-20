<script>
  let { errors = {} } = $props();

  let code = $state('');
  let recovery_code = $state('');
  let useRecovery = $state(false);
  let submitting = $state(false);

  async function submit(e) {
    e.preventDefault();
    submitting = true;
    try {
      const payload = useRecovery ? { recovery_code } : { code };
      const response = await fetch('/auth/two-factor-challenge', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify(payload),
      });
      if (response.ok) {
        window.location.href = '/dashboard';
      } else {
        const data = await response.json().catch(() => ({}));
        alert(data.message || 'Two-factor authentication failed.');
      }
    } finally {
      submitting = false;
    }
  }
</script>

<svelte:head>
  <title>Two-Factor Authentication — Syathir Auth</title>
</svelte:head>

<div class="min-h-screen bg-slate-950 flex flex-col justify-center py-12 sm:px-6 lg:px-8 text-slate-100">
  <div class="sm:mx-auto sm:w-full sm:max-w-md">
    <div class="mx-auto h-12 w-12 rounded-xl bg-gradient-to-tr from-rose-500 to-orange-400 flex items-center justify-center font-black text-2xl text-white shadow-xl shadow-rose-500/20">
      S
    </div>
    <h2 class="mt-6 text-center text-3xl font-extrabold text-white tracking-tight">
      Two-Factor Authentication
    </h2>
    <p class="mt-2 text-center text-sm text-slate-400">
      {#if !useRecovery}
        Confirm access to your account using your authentication code.
      {:else}
        Confirm access to your account using one of your emergency recovery codes.
      {/if}
    </p>
  </div>

  <div class="mt-8 sm:mx-auto sm:w-full sm:max-w-md">
    <div class="bg-slate-900 py-8 px-4 shadow-2xl sm:rounded-2xl sm:px-10 border border-slate-800">
      <form class="space-y-6" onsubmit={submit}>
        {#if !useRecovery}
          <div>
            <label for="code" class="block text-sm font-medium text-slate-300">Authentication Code</label>
            <div class="mt-1">
              <input
                id="code"
                type="text"
                inputmode="numeric"
                pattern="[0-9]*"
                autofocus
                autocomplete="one-time-code"
                required
                bind:value={code}
                class="appearance-none block w-full px-3 py-2 border border-slate-700 rounded-lg bg-slate-950 text-slate-100 text-center tracking-widest font-mono text-xl placeholder-slate-600 focus:outline-none focus:ring-2 focus:ring-rose-500 focus:border-transparent"
                placeholder="123456"
              />
            </div>
            {#if errors.code}
              <p class="mt-1 text-xs text-rose-500">{errors.code}</p>
            {/if}
          </div>
        {:else}
          <div>
            <label for="recovery_code" class="block text-sm font-medium text-slate-300">Recovery Code</label>
            <div class="mt-1">
              <input
                id="recovery_code"
                type="text"
                autofocus
                required
                bind:value={recovery_code}
                class="appearance-none block w-full px-3 py-2 border border-slate-700 rounded-lg bg-slate-950 text-slate-100 font-mono text-sm placeholder-slate-600 focus:outline-none focus:ring-2 focus:ring-rose-500 focus:border-transparent"
                placeholder="abcdef-123456"
              />
            </div>
            {#if errors.recovery_code}
              <p class="mt-1 text-xs text-rose-500">{errors.recovery_code}</p>
            {/if}
          </div>
        {/if}

        <div class="flex items-center justify-between">
          <button
            type="button"
            onclick={() => (useRecovery = !useRecovery)}
            class="text-xs text-slate-400 hover:text-slate-200 underline cursor-pointer"
          >
            {#if !useRecovery}
              Use a recovery code
            {:else}
              Use an authentication code
            {/if}
          </button>
        </div>

        <div>
          <button
            type="submit"
            disabled={submitting}
            class="w-full flex justify-center py-2.5 px-4 border border-transparent rounded-lg shadow-sm text-sm font-medium text-white bg-rose-600 hover:bg-rose-500 focus:outline-none focus:ring-2 focus:ring-offset-2 focus:ring-rose-500 transition-colors disabled:opacity-50"
          >
            {submitting ? 'Verifying...' : 'Verify & Continue'}
          </button>
        </div>
      </form>
    </div>
  </div>
</div>
