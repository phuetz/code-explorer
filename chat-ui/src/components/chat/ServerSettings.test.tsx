import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, expect, it, vi } from 'vitest';
import { ServerSettings } from './ServerSettings';
import { mcpClient } from '../../api/mcp-client';
import type { LlmConfigState } from '../../hooks/use-llm-config';
afterEach(() => vi.restoreAllMocks());
it('offers server profiles without ever asking for API keys or endpoints', async () => {
  const refresh = vi.fn();
  const llm = {
    status: 'ready',
    message: '',
    refresh,
    config: {
      configured: true,
      serverManaged: true,
      provider: 'ollama',
      model: 'local',
      providers: ['ollama', 'openai', 'anthropic', 'gemini', 'compatible'].map((id) => ({
        id,
        model: `${id}-model`,
        ready: true,
      })),
    },
  } as unknown as LlmConfigState;
  const select = vi.spyOn(mcpClient, 'selectChatModel').mockResolvedValue({ configured: true });
  render(<ServerSettings llm={llm} />);
  fireEvent.click(screen.getByLabelText('Configurer le modèle'));
  expect(screen.getAllByRole('option')).toHaveLength(5);
  expect(screen.queryByLabelText(/clé API|URL/i)).toBeNull();
  fireEvent.change(screen.getByLabelText('Fournisseur'), { target: { value: 'anthropic' } });
  expect((screen.getByLabelText('Modèle') as HTMLInputElement).value).toBe('anthropic-model');
  fireEvent.click(screen.getByText('Enregistrer'));
  await waitFor(() => expect(select).toHaveBeenCalledWith('anthropic', 'anthropic-model'));
  expect(refresh).toHaveBeenCalled();
});
