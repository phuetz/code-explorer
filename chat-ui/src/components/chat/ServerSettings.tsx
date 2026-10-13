import { useState } from 'react';
import { createPortal } from 'react-dom';
import { mcpClient } from '../../api/mcp-client';
import type { LlmConfigState } from '../../hooks/use-llm-config';
import { useChatStore } from '../../stores/chat-store';

export function ServerSettings({ llm }: { llm: LlmConfigState }) {
  const [open, setOpen] = useState(false);
  const [provider, setProvider] = useState('');
  const [model, setModel] = useState('');
  const [error, setError] = useState('');
  const [busy, setBusy] = useState(false);
  const streaming = useChatStore((s) => s.isStreaming);
  return (
    <>
      <button
        className="control-button rounded-md border px-2 py-1 text-xs"
        aria-label="Configurer le modèle"
        disabled={streaming}
        onClick={() => {
          setProvider(llm.config?.provider ?? 'ollama');
          setModel(llm.config?.model ?? '');
          setError('');
          setOpen(true);
        }}
      >
        {llm.config?.provider} · {llm.config?.model}
      </button>
      {open &&
        createPortal(
          <div
            className="fixed inset-0 z-50 flex items-center justify-center bg-black/60 p-4"
            role="dialog"
            aria-modal="true"
            aria-label="Configuration du modèle"
          >
            <form
              className="w-full max-w-lg space-y-4 rounded-xl border border-slate-600 bg-slate-900 p-6 text-slate-100"
              onSubmit={async (event) => {
                event.preventDefault();
                setBusy(true);
                setError('');
                try {
                  await mcpClient.selectChatModel(provider, model);
                  await llm.refresh();
                  setOpen(false);
                } catch (e) {
                  setError(e instanceof Error ? e.message : String(e));
                } finally {
                  setBusy(false);
                }
              }}
            >
              <h2 className="text-lg font-semibold">Modèle de langage</h2>
              <label className="block text-sm">
                Fournisseur
                <select
                  className="mt-1 w-full rounded border border-slate-600 bg-slate-950 p-2"
                  value={provider}
                  onChange={(e) => {
                    setProvider(e.target.value);
                    setModel(
                      llm.config?.providers?.find((p) => p.id === e.target.value)?.model ?? ''
                    );
                  }}
                >
                  {llm.config?.providers?.map((p) => (
                    <option key={p.id} value={p.id} disabled={!p.ready}>
                      {p.id}
                      {p.ready ? '' : ' — clé serveur absente'}
                    </option>
                  ))}
                </select>
              </label>
              <label className="block text-sm">
                Modèle
                <input
                  className="mt-1 w-full rounded border border-slate-600 bg-slate-950 p-2"
                  value={model}
                  onChange={(e) => setModel(e.target.value)}
                  maxLength={160}
                  required
                />
              </label>
              <p className="text-xs text-slate-300">
                Ollama fonctionne localement. Un fournisseur distant reçoit les questions et les
                extraits consultés. L’administrateur configure les fournisseurs et leurs clés sur le
                serveur.
              </p>
              {error && (
                <p role="alert" className="text-sm text-red-300">
                  {error}
                </p>
              )}
              <div className="flex justify-end gap-2">
                <button
                  type="button"
                  disabled={busy}
                  className="rounded border border-slate-600 px-4 py-2"
                  onClick={() => setOpen(false)}
                >
                  Annuler
                </button>
                <button disabled={busy || streaming} className="rounded bg-violet-600 px-4 py-2">
                  Enregistrer
                </button>
              </div>
            </form>
          </div>,
          document.body
        )}
    </>
  );
}
