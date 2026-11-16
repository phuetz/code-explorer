import { afterEach, expect, it, vi } from 'vitest';
import { MCPClient } from './mcp-client';

afterEach(() => { vi.useRealTimers(); vi.unstubAllGlobals(); });
for (const stage of ['headers', 'body']) {
  it(`times out an idle chat during ${stage}`, async () => {
    vi.useFakeTimers();
    const cancel = vi.fn();
    vi.stubGlobal('fetch', vi.fn(() => stage === 'headers' ? new Promise<Response>(() => {}) : Promise.resolve(new Response(new ReadableStream({ cancel })))));
    const result = new MCPClient().chatStream('repo', 'q', [], vi.fn());
    const rejected = expect(result).rejects.toThrow(/inactif|délai/i);
    await vi.advanceTimersByTimeAsync(60_001);
    await rejected;
    if (stage === 'body') expect(cancel).toHaveBeenCalled();
  });
}
it('keeps each tab model choice local to its requests', async () => {
  const fetch = vi.fn(async (url: string) => url.endsWith('/api/chat')
    ? new Response('data: [DONE]\n\n')
    : new Response(JSON.stringify({ configured:true, serverManaged:true, provider:'ollama', model:'default' })));
  vi.stubGlobal('fetch', fetch);
  const first = new MCPClient();
  const other = new MCPClient();
  await first.selectChatModel('profile', 'approved');
  await first.chatStream('repo', 'q', [], vi.fn());
  await other.chatStream('repo', 'q', [], vi.fn());
  const calls = fetch.mock.calls as unknown as [string, RequestInit][];
  expect(JSON.parse(String(calls[1][1].body)).selection).toEqual({ provider:'profile', model:'approved' });
  expect(JSON.parse(String(calls[2][1].body)).selection).toBeUndefined();
});
