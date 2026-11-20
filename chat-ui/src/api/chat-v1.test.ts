import { afterEach, describe, expect, it, vi } from 'vitest';
import { MCPClient, ChatStreamError, type ToolCallStreamEvent } from './mcp-client';

function response(text: string) {
  const bytes = new TextEncoder().encode(text);
  return new Response(
    new ReadableStream({
      start(controller) {
        for (const byte of bytes) controller.enqueue(new Uint8Array([byte]));
        controller.close();
      },
    }),
    { headers: { 'Content-Type': 'text/event-stream' } }
  );
}
afterEach(() => vi.unstubAllGlobals());
describe('V1 streaming contract', () => {
  it('preserves UTF-8, CRLF, whitespace, multiline data and all tool phases', async () => {
    const phases = ['pending', 'start', 'end']
      .map(
        (phase) =>
          `event: tool_call\r\ndata: ${JSON.stringify({ phase, id: 'c1', name: 'query', args: '{}', success: true })}\r\n\r\n`
      )
      .join('');
    vi.stubGlobal(
      'fetch',
      vi.fn(async () =>
        response(
          `:keepalive\r\n\r\n${phases}data: {"delta":" élève "}\r\n\r\ndata: ligne 1\r\ndata: ligne 2\r\n\r\ndata: [DONE]\r\n\r\n`
        )
      )
    );
    let text = '';
    const events: ToolCallStreamEvent[] = [];
    await new MCPClient().chatStream(
      'repo',
      'question',
      [],
      (delta) => {
        text += delta;
      },
      undefined,
      (event) => events.push(event)
    );
    expect(text).toBe(' élève ligne 1\nligne 2');
    expect(events.map((e) => e.phase)).toEqual(['pending', 'start', 'end']);
  });
  it('does not leak tool events into text when no tool callback is installed', async () => {
    vi.stubGlobal(
      'fetch',
      vi.fn(async () => response('event: tool_call\ndata: {"phase":"start"}\n\ndata: [DONE]\n\n'))
    );
    const delta = vi.fn();
    await new MCPClient().chatStream('repo', 'q', [], delta);
    expect(delta).not.toHaveBeenCalled();
  });
  it('reports a truncated stream instead of silently succeeding', async () => {
    vi.stubGlobal(
      'fetch',
      vi.fn(async () => response('data: texte partiel\n\n'))
    );
    await expect(new MCPClient().chatStream('repo', 'q', [], vi.fn())).rejects.toThrow(
      /interrompu/
    );
  });
  it('surfaces server errors and cancels the reader', async () => {
    const cancel = vi.fn();
    vi.stubGlobal(
      'fetch',
      vi.fn(
        async () =>
          new Response(
            new ReadableStream({
              start(c) {
                c.enqueue(
                  new TextEncoder().encode('event: error\ndata: Fournisseur indisponible\n\n')
                );
              },
              cancel,
            })
          )
      )
    );
    await expect(new MCPClient().chatStream('repo', 'q', [], vi.fn())).rejects.toBeInstanceOf(
      ChatStreamError
    );
    expect(cancel).toHaveBeenCalled();
  });
  it('passes cancellation to fetch', async () => {
    const controller = new AbortController();
    controller.abort();
    const fetch = vi.fn(async (_url, init: RequestInit) => {
      expect(init.signal).toBe(controller.signal);
      throw new DOMException('cancelled', 'AbortError');
    });
    vi.stubGlobal('fetch', fetch);
    await expect(
      new MCPClient().chatStream('repo', 'q', [], vi.fn(), controller.signal)
    ).rejects.toMatchObject({ name: 'AbortError' });
  });
  it('keeps the access token in memory and sends only model selection', async () => {
    const fetch = vi.fn(async () => new Response('{"configured":true}'));
    vi.stubGlobal('fetch', fetch);
    const client = new MCPClient();
    const before = JSON.stringify(localStorage);
    client.setAccessToken('tab-access-token');
    await client.selectChatModel('anthropic', 'my-model');
    const [url, init] = fetch.mock.calls[0] as unknown as [string, RequestInit];
    expect(url).toBe('/api/llm-config');
    expect(init.body).toBe('{"provider":"anthropic","model":"my-model"}');
    expect(new Headers(init.headers).get('Authorization')).toBe('Bearer tab-access-token');
    expect(JSON.stringify(localStorage)).toBe(before);
    client.setAccessToken('');
    await client.llmConfig();
    expect(
      new Headers((fetch.mock.calls[1] as unknown as [string, RequestInit])[1].headers).has(
        'Authorization'
      )
    ).toBe(false);
  });
});
