import React, { useState } from 'react';
import { Head, Link } from '@inertiajs/react';

interface LoginProps {
  status?: string | null;
}

export default function Login({ status = null }: LoginProps) {
  const [email, setEmail] = useState('');
  const [password, setPassword] = useState('');
  const [remember, setRemember] = useState(false);
  const [showPassword, setShowPassword] = useState(false);
  const [submitting, setSubmitting] = useState(false);
  const [errorMessage, setErrorMessage] = useState('');

  async function handleSubmit(e: React.FormEvent) {
    e.preventDefault();
    setSubmitting(true);
    setErrorMessage('');
    try {
      const match = document.cookie.match(/(?:^|;\s*)_syathir_csrf=([^;]+)/);
      const headers: Record<string, string> = { 'Content-Type': 'application/json' };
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
        setErrorMessage(data.detail || data.error || data.message || 'Invalid credentials.');
      }
    } catch {
      setErrorMessage('Unable to reach the authentication server.');
    } finally {
      setSubmitting(false);
    }
  }

  return (
    <>
      <Head title="Sign in — Syathir" />
      <div className="relative flex min-h-dvh flex-col justify-between overflow-x-hidden bg-[#040509] px-4 py-4 text-zinc-100 antialiased selection:bg-amber-400/25 selection:text-amber-200 sm:px-6 sm:py-5">
        <div className="pointer-events-none fixed inset-0">
          <div className="absolute inset-0 bg-[radial-gradient(ellipse_at_top,_#0c1428_0%,_#040509_65%)]" />
          <div
            className="absolute left-1/2 top-1/3 h-[420px] w-[420px] -translate-x-1/2 -translate-y-1/2 rounded-full blur-3xl"
            style={{
              background:
                'radial-gradient(circle, rgba(251, 191, 36, 0.11) 0%, rgba(217, 119, 6, 0.04) 45%, transparent 72%)',
            }}
          />
        </div>

        <header className="relative z-10 mx-auto flex w-full max-w-5xl items-center justify-between">
          <Link
            href="/"
            className="group inline-flex items-center gap-2.5 text-sm font-medium text-zinc-400 transition-colors duration-200 hover:text-amber-200"
          >
            <span className="inline-block transition-transform duration-200 group-hover:-translate-x-0.5" aria-hidden="true">
              &larr;
            </span>
            <span>Back</span>
          </Link>
          <span className="font-mono text-[11px] uppercase tracking-[0.2em] text-zinc-500">Syathir</span>
        </header>

        <main className="relative z-10 mx-auto my-auto w-full max-w-[400px] py-4">
          <div className="mb-5 flex flex-col items-center text-center">
            <div className="flex h-12 w-12 items-center justify-center rounded-2xl border border-amber-400/25 bg-amber-500/10 text-amber-300 shadow-[0_0_32px_-8px_rgba(245,158,11,0.5)] backdrop-blur-sm">
              <svg className="h-6 w-6" viewBox="0 0 32 32" fill="none" aria-hidden="true">
                <circle cx="16" cy="16" r="13" stroke="currentColor" strokeWidth="1.3" opacity="0.45" />
                <rect x="9" y="9" width="14" height="14" rx="1" stroke="currentColor" strokeWidth="1.6" />
                <rect x="9" y="9" width="14" height="14" rx="1" transform="rotate(45 16 16)" stroke="currentColor" strokeWidth="1.6" />
                <circle cx="16" cy="16" r="2.2" fill="currentColor" />
              </svg>
            </div>
            <h1 className="mt-5 bg-gradient-to-b from-white via-zinc-100 to-amber-100/80 bg-clip-text text-2xl font-bold tracking-tight text-transparent">
              Sign in to your workspace
            </h1>
            <p className="mt-1.5 text-sm text-zinc-400">Enter your credentials to continue.</p>
          </div>

          <div className="rounded-2xl border border-white/[0.1] bg-white/[0.03] p-5 shadow-[0_24px_60px_-20px_rgba(0,0,0,0.8),inset_0_1px_0_rgba(255,255,255,0.08)] backdrop-blur-xl sm:p-7">
            {status && (
              <div className="mb-5 rounded-xl border border-emerald-400/25 bg-emerald-500/10 px-3.5 py-2.5 text-xs font-medium text-emerald-300">
                {status}
              </div>
            )}

            {errorMessage && (
              <div role="alert" className="mb-5 rounded-xl border border-rose-400/30 bg-rose-500/10 px-3.5 py-2.5 text-xs font-medium text-rose-200">
                {errorMessage}
              </div>
            )}

            <form className="space-y-4" onSubmit={handleSubmit}>
              <div>
                <label htmlFor="email" className="block text-xs font-medium tracking-wide text-zinc-300">
                  Email address
                </label>
                <input
                  id="email"
                  type="email"
                  autoComplete="email"
                  placeholder="admin@example.com"
                  required
                  value={email}
                  onChange={(e) => setEmail(e.target.value)}
                  className="mt-1.5 block w-full rounded-xl border border-white/[0.12] bg-black/45 px-3.5 py-2.5 text-sm text-zinc-100 placeholder-zinc-500 transition-all duration-200 focus:border-amber-400/60 focus:bg-black/65 focus:outline-none focus:ring-2 focus:ring-amber-400/20"
                />
              </div>

              <div>
                <div className="flex items-center justify-between">
                  <label htmlFor="password" className="block text-xs font-medium tracking-wide text-zinc-300">
                    Password
                  </label>
                  <button
                    type="button"
                    className="cursor-pointer rounded px-1 font-mono text-[11px] text-zinc-400 transition-colors hover:text-amber-300 focus:outline-none focus-visible:ring-1 focus-visible:ring-amber-300/60"
                    onClick={() => setShowPassword((v) => !v)}
                  >
                    {showPassword ? 'Hide' : 'Show'}
                  </button>
                </div>
                <input
                  id="password"
                  type={showPassword ? 'text' : 'password'}
                  autoComplete="current-password"
                  placeholder="••••••••"
                  required
                  value={password}
                  onChange={(e) => setPassword(e.target.value)}
                  className="mt-1.5 block w-full rounded-xl border border-white/[0.12] bg-black/45 px-3.5 py-2.5 text-sm text-zinc-100 placeholder-zinc-500 transition-all duration-200 focus:border-amber-400/60 focus:bg-black/65 focus:outline-none focus:ring-2 focus:ring-amber-400/20"
                />
              </div>

              <label className="flex cursor-pointer items-center gap-2.5 text-xs text-zinc-400 select-none">
                <input
                  type="checkbox"
                  checked={remember}
                  onChange={(e) => setRemember(e.target.checked)}
                  className="h-3.5 w-3.5 rounded border-white/20 bg-black/50 accent-amber-400"
                />
                <span>Keep me signed in</span>
              </label>

              <button
                type="submit"
                disabled={submitting}
                className="relative w-full cursor-pointer overflow-hidden rounded-full bg-gradient-to-b from-amber-300 via-amber-400 to-amber-500 px-5 py-2.5 text-sm font-semibold text-zinc-950 shadow-[inset_0_1px_0_rgba(255,255,255,0.5),0_12px_28px_-10px_rgba(251,191,36,0.5)] transition-all duration-300 ease-out hover:-translate-y-px hover:brightness-105 focus:outline-none focus-visible:ring-2 focus-visible:ring-amber-300/70 active:translate-y-0 disabled:cursor-not-allowed disabled:opacity-55"
              >
                {submitting ? 'Signing in…' : 'Sign in'}
              </button>
            </form>
          </div>
        </main>

        <footer className="relative z-10 mx-auto w-full max-w-5xl text-center font-mono text-[11px] text-zinc-500">
          Precision in Motion · Argon2id + CSRF Protected
        </footer>
      </div>
    </>
  );
}
