import { useEffect, useState, type ReactNode } from 'react';
import { mcpClient } from '../../api/mcp-client';

/** The access token lives only in this tab's client instance, never in persisted state. */
export function AccessGate({ children }: { children: ReactNode }) {
  const [unlocked, setUnlocked] = useState(false);
  const [token, setToken] = useState('');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  useEffect(() => mcpClient.onUnauthorized(() => {
    setUnlocked(false);
    setToken('');
    setError('Le jeton a expiré ou changé. Connecte-toi à nouveau.');
  }), []);
  if (unlocked) return children;
  return (
    <main className="flex min-h-screen items-center justify-center bg-slate-950 p-6 text-slate-100">
      <form
        className="w-full max-w-md space-y-5 rounded-2xl border border-slate-700 bg-slate-900 p-8"
        onSubmit={async (event) => {
          event.preventDefault();
          setBusy(true);
          setError('');
          mcpClient.setAccessToken(token);
          try {
            await mcpClient.listRepos();
            setToken('');
            setUnlocked(true);
          } catch {
            mcpClient.setAccessToken('');
            setError('Connexion refusée. Vérifie le jeton et le serveur.');
          } finally {
            setBusy(false);
          }
        }}
      >
        <div className="text-xs font-semibold uppercase tracking-widest text-violet-300">
          Code Explorer Chat
        </div>
        <h1 className="text-2xl font-semibold">Parle avec ton code</h1>
        <p className="text-sm text-slate-300">
          Connecte-toi avec le jeton d’accès fourni par ton administrateur.
        </p>
        <label className="block text-sm">
          Jeton d’accès
          <input
            autoFocus
            type="password"
            autoComplete="off"
            value={token}
            onChange={(event) => setToken(event.target.value)}
            className="mt-2 w-full rounded-lg border border-slate-600 bg-slate-950 p-3"
          />
        </label>
        <button
          disabled={busy || !token.trim()}
          className="w-full rounded-lg bg-violet-600 px-4 py-3 font-medium disabled:opacity-50"
        >
          {busy ? 'Connexion…' : 'Se connecter'}
        </button>
        {error && (
          <p role="alert" className="text-sm text-red-300">
            {error}
          </p>
        )}
        <p className="text-xs text-slate-400">
          Le jeton est oublié au rechargement de cet onglet. Les clés des modèles restent sur le
          serveur.
        </p>
      </form>
    </main>
  );
}
