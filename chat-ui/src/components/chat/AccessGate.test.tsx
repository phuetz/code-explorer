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

it('locks the tab again after a subsequent HTTP 401', async () => {
  vi.stubGlobal('fetch', vi.fn(async () => new Response('{"repos":[]}')));
  render(<AccessGate><div>Protected chat</div></AccessGate>);
  fireEvent.change(screen.getByLabelText('Jeton d’accès'), { target:{value:'tab-token'} });
  fireEvent.click(screen.getByText('Se connecter'));
  await screen.findByText('Protected chat');
  vi.stubGlobal('fetch', vi.fn(async () => new Response('Unauthorized', { status:401 })));
  await mcpClient.listRepos().catch(() => undefined);
  await screen.findByLabelText('Jeton d’accès');
  expect(screen.queryByText('Protected chat')).toBeNull();
  vi.unstubAllGlobals();
});
