import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, expect, it, vi } from 'vitest';
import { AccessGate } from './AccessGate';
import { mcpClient } from '../../api/mcp-client';
afterEach(() => vi.restoreAllMocks());
it('unlocks with a valid tab token without storing it', async () => {
  vi.spyOn(mcpClient, 'listRepos').mockResolvedValue([]);
  const token = vi.spyOn(mcpClient, 'setAccessToken');
  const before = JSON.stringify(localStorage);
  render(
    <AccessGate>
      <div>Chat accessible</div>
    </AccessGate>
  );
  fireEvent.change(screen.getByLabelText('Jeton d’accès'), {
    target: { value: 'private-tab-token' },
  });
  fireEvent.click(screen.getByText('Se connecter'));
  await waitFor(() => expect(screen.getByText('Chat accessible')).toBeTruthy());
  expect(token).toHaveBeenCalledWith('private-tab-token');
  expect(JSON.stringify(localStorage)).toBe(before);
});
it('does not display a secret returned by an authentication failure', async () => {
  vi.spyOn(mcpClient, 'listRepos').mockRejectedValue(new Error('SECRET_PROVIDER_KEY'));
  const token = vi.spyOn(mcpClient, 'setAccessToken');
  render(
    <AccessGate>
      <div>private-content</div>
    </AccessGate>
  );
  fireEvent.change(screen.getByLabelText('Jeton d’accès'), { target: { value: 'bad-token' } });
  fireEvent.click(screen.getByText('Se connecter'));
  await waitFor(() => expect(screen.getByRole('alert').textContent).toContain('Connexion refusée'));
  expect(token).toHaveBeenLastCalledWith('');
  expect(screen.queryByText('private-content')).toBeNull();
  expect(document.body.textContent).not.toContain('SECRET_PROVIDER_KEY');
});
