import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { LlmStatus } from './LlmStatus';
import { copyTextToClipboard } from '../../utils/clipboard';
import type { LlmConfigState } from '../../hooks/use-llm-config';

vi.mock('../../utils/clipboard', () => ({
  copyTextToClipboard: vi.fn(async () => true),
}));

const readyState: LlmConfigState = {
  status: 'ready',
  config: {
    configured: true,
    provider: 'chatgpt',
    model: 'gpt-5.5',
    reasoningEffort: 'high',
    maxTokens: 8192,
  },
  message: 'chatgpt / gpt-5.5',
  refresh: vi.fn(async () => undefined),
  save: vi.fn(async () => undefined),
  test: vi.fn(async () => ({
    ok: true,
    provider: 'ollama',
    model: 'local-code-model:latest',
    elapsedMs: 35,
    responsePreview: 'OK',
  })),
  listModels: vi.fn(async () => [
    'local-code-model:latest',
    'local-general-model:latest',
    'local-fast-model:latest',
  ]),
  tailnetHosts: vi.fn(async () => ({
    available: true,
    hosts: [
      {
        hostName: 'TAILNET-HOST',
        dnsName: 'tailnet-host.tail-example.ts.net',
        os: 'windows',
        tailscaleIp: '100.64.0.10',
        online: true,
        active: true,
      },
      {
        hostName: 'workstation-linux',
        dnsName: 'workstation-linux.tail-example.ts.net',
        os: 'linux',
        tailscaleIp: '100.64.0.11',
        online: true,
        active: true,
      },
    ],
  })),
};

describe('LlmStatus', () => {
  beforeEach(() => {
    vi.clearAllMocks();
  });

  it('does not discover private machines when opening or refreshing settings', async () => {
    render(<LlmStatus llm={readyState} />);
    fireEvent.click(screen.getByRole('button', { name: /configuration llm/i }));
    fireEvent.click(screen.getByRole('button', { name: /rafraîchir/i }));
    expect(readyState.tailnetHosts).not.toHaveBeenCalled();
    expect(screen.queryByRole('button', { name: /tailnet-host|workstation linux/i })).toBeNull();
  });

  it('uses manual model input without unavailable provider probes', () => {
    render(<LlmStatus llm={readyState} />);
    fireEvent.click(screen.getByRole('button', { name: /configuration llm/i }));
    fireEvent.click(screen.getByRole('button', { name: /choisir ollama local/i }));
    expect(readyState.listModels).not.toHaveBeenCalled();
    expect(readyState.test).not.toHaveBeenCalled();
    expect(screen.queryByRole('button', { name: /^modèles$|^tester$/i })).toBeNull();
    fireEvent.change(screen.getByRole('textbox', { name: /^modèle$/i }), { target: { value: 'my-model' } });
    expect((screen.getByRole('button', { name: /enregistrer/i }) as HTMLButtonElement).disabled).toBe(false);
  });

  it('opens detailed LLM settings from the header badge', async () => {
    render(<LlmStatus llm={readyState} />);

    fireEvent.click(screen.getByRole('button', { name: /configuration llm/i }));

    const dialog = screen.getByRole('dialog', { name: /détails de la configuration llm/i });
    expect(dialog).toBeTruthy();
    expect(dialog.className).toContain('fixed');
    expect(dialog.className).toContain('z-[100]');
    expect(screen.getAllByText('chatgpt').length).toBeGreaterThan(0);
    expect(screen.getAllByText('gpt-5.5').length).toBeGreaterThan(0);
    expect(screen.getAllByText('high').length).toBeGreaterThan(0);
    expect(screen.getByText(/config-chatgpt\.cmd -Model gpt-5\.5 -Reasoning xhigh/)).toBeTruthy();
    expect(screen.getByRole('button', { name: /configuration llm en low/i })).toBeTruthy();
    expect(screen.getByRole('button', { name: /configuration llm en medium/i })).toBeTruthy();
    expect(screen.getByRole('button', { name: /configuration llm en high/i })).toBeTruthy();
    expect(screen.getByRole('button', { name: /configuration llm en xhigh/i })).toBeTruthy();
    expect(screen.getByRole('button', { name: /choisir ollama local/i })).toBeTruthy();
    expect(screen.queryByRole('button', { name: /choisir tailnet-host ollama/i })).toBeNull();
    expect(screen.getByRole('button', { name: /choisir lm studio local/i })).toBeTruthy();
  });

  it('copies the selected reasoning preset command', async () => {
    render(<LlmStatus llm={readyState} />);

    fireEvent.click(screen.getByRole('button', { name: /configuration llm/i }));
    fireEvent.click(screen.getByRole('button', { name: /configuration llm en xhigh/i }));

    await waitFor(() => {
      expect(copyTextToClipboard).toHaveBeenCalledWith(
        '.\\config-chatgpt.cmd -Model gpt-5.5 -Reasoning xhigh -MaxTokens 8192'
      );
    });
  });

  it('copies high without forcing xhigh', async () => {
    render(<LlmStatus llm={readyState} />);

    fireEvent.click(screen.getByRole('button', { name: /configuration llm/i }));
    fireEvent.click(screen.getByRole('button', { name: /configuration llm en high/i }));

    await waitFor(() => {
      expect(copyTextToClipboard).toHaveBeenCalledWith(
        '.\\config-chatgpt.cmd -Model gpt-5.5 -Reasoning high -MaxTokens 8192'
      );
    });
  });

  it('saves the selected local provider without sending an empty API key', async () => {
    render(<LlmStatus llm={readyState} />);

    fireEvent.click(screen.getByRole('button', { name: /configuration llm/i }));
    fireEvent.click(screen.getByRole('button', { name: /choisir ollama local/i }));
    fireEvent.change(screen.getByRole('textbox', { name: /^modèle$/i }), { target: { value: 'local-code-model:latest' } });
    fireEvent.click(screen.getByRole('button', { name: /enregistrer/i }));

    await waitFor(() => {
      expect(readyState.save).toHaveBeenCalledWith({
        provider: 'ollama',
        baseUrl: 'http://localhost:11434/v1',
        model: 'local-code-model:latest',
        apiKey: undefined,
        reasoningEffort: 'none',
        maxTokens: 4096,
      });
    });
  });

  it('sends an explicit empty key only after confirming the edit with Save', async () => {
    render(<LlmStatus llm={readyState} />);
    fireEvent.click(screen.getByRole('button', { name: /configuration llm/i }));
    const clear = screen.getByRole<HTMLInputElement>('checkbox', { name: /effacer la clé enregistrée/i });
    expect(clear.checked).toBe(false);
    fireEvent.click(clear);
    expect(readyState.save).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: /enregistrer/i }));
    await waitFor(() => {
      expect(readyState.save).toHaveBeenCalledWith(expect.objectContaining({ apiKey: '' }));
      expect(clear.checked).toBe(false);
    });
  });

  it('keeps a manual model and saves the configured endpoint', async () => {
    render(<LlmStatus llm={readyState} />);
    fireEvent.click(screen.getByRole('button', { name: /configuration llm/i }));
    fireEvent.click(screen.getByRole('button', { name: /choisir lm studio local/i }));
    expect((screen.getByRole('button', { name: /enregistrer/i }) as HTMLButtonElement).disabled).toBe(true);
    fireEvent.change(screen.getByRole('textbox', { name: /^modèle$/i }), { target: { value: 'my-model' } });
    fireEvent.click(screen.getByRole('button', { name: /enregistrer/i }));
    await waitFor(() => expect(readyState.save).toHaveBeenCalledWith(expect.objectContaining({ model: 'my-model', baseUrl: 'http://localhost:1234/v1' })));
    expect(readyState.listModels).not.toHaveBeenCalled();
  });
});
