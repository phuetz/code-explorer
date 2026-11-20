// Same-origin requests keep access tokens away from configurable remote URLs.
const MCP_BASE_URL = '';
const CONFIG_REQUEST_TIMEOUT_MS = 15_000;
const TAILNET_REQUEST_TIMEOUT_MS = 5_000;
const CONFIG_TEST_TIMEOUT_MS = 60_000;
const PDF_EXPORT_TIMEOUT_MS = 180_000;
const WORKDOC_EXTRACT_TIMEOUT_MS = 90_000;
const WORKDOC_EXPORT_TIMEOUT_MS = 180_000;
const WORKDOC_STATE_TIMEOUT_MS = 15_000;

export interface RepoInfo {
  id?: string;
  name: string;
  path?: string;
  indexedAt?: string;
  lastCommit?: string;
  stats?: Record<string, number>;
}

export interface FileTreeNode {
  name: string;
  path: string;
  isDir: boolean;
  children: FileTreeNode[];
}

export interface SourceContent {
  path: string;
  content: string;
  language?: string;
  totalLines: number;
  startLine: number;
  endLine: number;
  truncated: boolean;
}

export interface GraphNode {
  id: string;
  label: string;
  name: string;
  filePath: string;
  startLine?: number;
  endLine?: number;
  language?: string;
  community?: string;
  description?: string;
  returnType?: string;
  parameterCount?: number;
  isTraced?: boolean;
  isDeadCandidate?: boolean;
  complexity?: number;
  depth?: number;
}

export interface GraphEdge {
  id: string;
  source: string;
  target: string;
  relType: string;
  confidence: number;
}

export interface GraphPayload {
  nodes: GraphNode[];
  edges: GraphEdge[];
  stats: {
    nodeCount: number;
    edgeCount: number;
    truncated: boolean;
  };
}

export interface SymbolSearchResult {
  nodeId: string;
  name: string;
  label: string;
  filePath: string;
  score: number;
  startLine?: number;
  endLine?: number;
}

export interface LlmConfigInfo {
  configured: boolean;
  serverManaged?: boolean;
  providers?: { id: string; model: string; ready: boolean }[];
  provider?: string;
  model?: string;
  reasoningEffort?: string;
  maxTokens?: number;
  bigContextModel?: string;
}

export interface LlmConfigUpdate {
  provider: string;
  baseUrl: string;
  model: string;
  apiKey?: string;
  reasoningEffort?: string;
  maxTokens?: number;
}

export interface LlmConfigTestResult {
  ok: boolean;
  provider: string;
  model: string;
  elapsedMs: number;
  responsePreview?: string;
}

export interface LlmModelList {
  provider: string;
  baseUrl: string;
  models: string[];
}

export interface TailnetHostInfo {
  hostName: string;
  dnsName?: string;
  os?: string;
  tailscaleIp?: string;
  online: boolean;
  active: boolean;
}

export interface TailnetHostsInfo {
  available: boolean;
  hosts: TailnetHostInfo[];
  error?: string | null;
}

export interface DiagnosticsRepoInfo {
  id: string;
  name: string;
  indexedAt?: string;
  pathExposed: boolean;
}

export interface ChatGptOAuthDiagnostics {
  loggedIn: boolean;
  status: 'logged_in' | 'missing' | 'incomplete' | 'invalid' | 'unreadable' | string;
  tokenFilePresent: boolean;
  tokenFileReadable: boolean;
  refreshTokenPresent: boolean;
  lastRefresh?: string | null;
  storage: string;
  errorKind?: string;
}

export interface DiagnosticsInfo {
  service: string;
  version: string;
  generatedAtUnixMs: number;
  httpAuthRequired: boolean;
  repoPathsExposed: boolean;
  repos: {
    count: number;
    names: DiagnosticsRepoInfo[];
  };
  llm: LlmConfigInfo;
  auth?: {
    chatgptOAuth?: ChatGptOAuthDiagnostics;
  };
}

export interface PdfExportRequest {
  filename: string;
  html: string;
}

export interface WorkdocExportRequest {
  filename: string;
  title: string;
  markdown: string;
}

export interface WorkdocExtractedQuestion {
  id: string;
  order: number;
  label: string;
  text: string;
  context: string;
}

export interface WorkdocQuestionGroup {
  id: string;
  label: string;
  color: {
    family: string;
    label: string;
    value: string;
  };
  questionCount: number;
  questionIds: string[];
}

export interface WorkdocExtractResult {
  document: {
    filename: string;
    bytes: number;
    markdownChars: number;
  };
  questions: WorkdocExtractedQuestion[];
  questionGroups?: WorkdocQuestionGroup[];
  sourceMarkdown: string;
}

export interface WorkdocStateResponse<TDocument = unknown> {
  id: string;
  savedAtUnixMs: number;
  document: TDocument;
}

export interface WorkdocStateSummary {
  id: string;
  filename: string;
  repo?: string;
  repoName?: string;
  importedAt: number;
  savedAtUnixMs: number;
  questionCount: number;
}

export interface WorkdocStateListResponse {
  documents: WorkdocStateSummary[];
}

export interface WorkdocDeleteResponse {
  id: string;
  deleted: boolean;
}

export interface ChatHistoryMessage {
  role: 'user' | 'assistant' | 'system';
  content: string;
}

export class ChatStreamError extends Error {
  constructor(message: string) {
    super(message);
    this.name = 'ChatStreamError';
  }
}

interface JsonRpcResponse<T> {
  jsonrpc: '2.0';
  id: number | string | null;
  result?: T;
  error?: { code: number; message: string; data?: unknown };
}

/**
 * MCP tool envelope. Tools return a Markdown summary in `content` for the LLM
 * and may attach typed structured data in `_meta` for direct UI consumption.
 */
export interface McpToolResult {
  content: Array<{ type: string; text: string }>;
  _meta?: Record<string, unknown>;
}

/**
 * `_meta` payload for `list_sfd_pages`.
 */
export interface SfdPagesMeta {
  pages: string[];
  drafts: string[];
  docsDir: string;
  missing: boolean;
}

/**
 * `_meta` payload for `write_sfd_draft`.
 */
export interface SfdDraftWrittenMeta {
  path: string;
  bytes: number;
}

/**
 * Severity tag from `code-explorer-rag::validator::Severity`.
 */
export type SfdValidationSeverity = 'red' | 'yellow';

/**
 * Per-issue diagnostic, mirrors `code-explorer-rag::validator::Issue`.
 */
export interface SfdValidationIssue {
  severity: SfdValidationSeverity;
  kind: string;
  line?: number;
  detail: string;
}

/**
 * Per-page report, mirrors `code-explorer-rag::validator::PageReport`.
 */
export interface SfdValidationPageReport {
  path: string;
  issues: SfdValidationIssue[];
}

/**
 * Full validation report, mirrors `code-explorer-rag::validator::ValidationReport`.
 */
export interface SfdValidationReport {
  repo: string;
  generated_at: string;
  total_pages: number;
  pages_with_issues: number;
  red_count: number;
  yellow_count: number;
  by_kind: Record<string, number>;
  pages: SfdValidationPageReport[];
}

/**
 * `_meta` payload for `validate_sfd`.
 */
export interface SfdValidateMeta {
  report: SfdValidationReport;
  status: 'green' | 'yellow' | 'red';
}

/**
 * Tool-call lifecycle event surfaced by the chat stream. The Rust side emits
 * one `phase: "start"` per tool dispatch followed by a `phase: "end"` once
 * the backend returned (or failed). The chat-ui collects them and renders a
 * "🔍 Exécute search_code…" / "✓ search_code" badge on the assistant
 * bubble.
 */
export type ToolCallStreamEvent =
  | { phase: 'pending' | 'start'; id: string; name: string; args: string }
  | { phase: 'end'; id: string; name: string; success: boolean };

const HTTP_TOKEN_KEY = 'code-explorer.httpToken';

/**
 * `code-explorer serve` requires CODE_EXPLORER_HTTP_TOKEN by default. The
 * bundled UI cannot know it at build time, so the operator stores it once in
 * the browser (`localStorage.setItem('code-explorer.httpToken', '<token>')`) —
 * the same key the generated documentation pages already read — or opens the
 * UI with `#token=<token>` (what the portable kit launcher does): the fragment
 * is never sent to the server, it is moved into localStorage and removed from
 * the address bar.
 */
function storedHttpToken(): string | undefined {
  try {
    const hash = new URLSearchParams(window.location.hash.replace(/^#/, ''));
    const fromHash = hash.get('token');
    if (fromHash) {
      window.localStorage.setItem(HTTP_TOKEN_KEY, fromHash);
      hash.delete('token');
      const rest = hash.toString();
      window.history.replaceState(
        null,
        '',
        window.location.pathname + window.location.search + (rest ? `#${rest}` : '')
      );
    }
    return (
      window.localStorage.getItem(HTTP_TOKEN_KEY) ||
      window.localStorage.getItem('CODE_EXPLORER_HTTP_TOKEN') ||
      undefined
    );
  } catch {
    return undefined;
  }
}

export class MCPClient {
  readonly baseUrl: string;
  private token?: string;
  private unauthorizedListeners = new Set<() => void>();
  private selection?: { provider: string; model: string; maxTokens?: number };

  constructor(baseUrl: string = MCP_BASE_URL, token?: string) {
    this.baseUrl = baseUrl;
    this.token = token ?? storedHttpToken() ?? import.meta.env.VITE_MCP_TOKEN;
  }

  setAccessToken(token: string): void {
    this.token = token.trim() || undefined;
  }

  onUnauthorized(listener: () => void): () => void {
    this.unauthorizedListeners.add(listener);
    return () => { this.unauthorizedListeners.delete(listener); };
  }

  async selectChatModel(provider: string, model: string): Promise<LlmConfigInfo> {
    const response = await this.request(
      '/api/llm-config',
      {
        method: 'POST',
        headers: this.headers(),
        body: JSON.stringify({ provider, model }),
      },
      'configuration',
      CONFIG_REQUEST_TIMEOUT_MS
    );
    const config: LlmConfigInfo = await response.json();
    this.selection = { provider, model, maxTokens: config.maxTokens };
    return config;
  }

  private headers(extra: Record<string, string> = {}): HeadersInit {
    const h: Record<string, string> = { 'Content-Type': 'application/json', ...extra };
    if (this.token) h['Authorization'] = `Bearer ${this.token}`;
    return h;
  }

  private backendLabel(): string {
    return this.baseUrl || 'le serveur de cette page';
  }

  private async request(
    path: string,
    init: RequestInit,
    action: string,
    timeoutMs?: number
  ): Promise<Response> {
    let res: Response;
    let requestInit = init;
    let timedOut = false;
    let timeout: ReturnType<typeof setTimeout> | undefined;
    let onAbort: (() => void) | undefined;

    if (timeoutMs !== undefined) {
      const controller = new AbortController();
      const upstreamSignal = init.signal;
      if (upstreamSignal?.aborted) {
        controller.abort(upstreamSignal.reason);
      } else if (upstreamSignal) {
        onAbort = () => controller.abort(upstreamSignal.reason);
        upstreamSignal.addEventListener('abort', onAbort, { once: true });
      }
      timeout = setTimeout(() => {
        timedOut = true;
        controller.abort();
      }, timeoutMs);
      requestInit = { ...init, signal: controller.signal };
    }

    try {
      res = await fetch(`${this.baseUrl}${path}`, requestInit);
    } catch (e) {
      if (timedOut) {
        throw new Error(
          `${action}: délai d'attente dépassé après ${Math.round(timeoutMs! / 1000)}s via ${this.backendLabel()}. Vérifie que le service serve-chat est disponible, puis réessaie.`,
          { cause: e }
        );
      }
      if (e instanceof DOMException && e.name === 'AbortError') {
        throw e;
      }
      const reason = e instanceof Error ? e.message : String(e);
      throw new Error(
        `${action}: serveur Code Explorer injoignable via ${this.backendLabel()}. Vérifie la connexion et le service serve-chat auprès de ton administrateur. (${reason})`,
        { cause: e }
      );
    } finally {
      if (timeout !== undefined) clearTimeout(timeout);
      if (onAbort) init.signal?.removeEventListener('abort', onAbort);
    }

    if (res.status === 401 && new Headers(requestInit.headers).get('Authorization') === (this.token ? `Bearer ${this.token}` : null)) {
      this.token = undefined;
      this.selection = undefined;
      for (const listener of this.unauthorizedListeners) listener();
    }
    if (res.status === 404 && (path === '/api/llm-config/models' || path === '/api/llm-config/test')) {
      throw new Error(
        'Cette fonction est indisponible sur ce serveur (HTTP 404). La liste des modèles et le test de connexion ne sont pas proposés ; saisissez le modèle manuellement dans la configuration.'
      );
    }
    if (!res.ok) {
      const body = await res.text().catch(() => '');
      const hint =
        res.status >= 500
          ? ` Vérifie que le service serve-chat est disponible via ${this.backendLabel()}.`
          : '';
      throw new Error(
        `${action}: HTTP ${res.status}${res.statusText ? ` ${res.statusText}` : ''}.${hint}${formatErrorBody(body)}`
      );
    }

    return res;
  }

  private apiPath(
    repo: string,
    suffix: string,
    params?: Record<string, string | number | undefined>
  ): string {
    const query = new URLSearchParams();
    for (const [key, value] of Object.entries(params ?? {})) {
      if (value !== undefined && value !== '') query.set(key, String(value));
    }
    const qs = query.toString();
    return `/api/repos/${encodeURIComponent(repo)}${suffix}${qs ? `?${qs}` : ''}`;
  }

  async health(): Promise<{ status: string; service: string; version: string }> {
    const res = await this.request('/health', { headers: this.headers() }, 'health');
    return res.json();
  }

  async listRepos(): Promise<RepoInfo[]> {
    const res = await this.request('/api/repos', { headers: this.headers() }, 'list_repos');
    const data = await res.json();
    return Array.isArray(data?.repos) ? data.repos : [];
  }

  async llmConfig(): Promise<LlmConfigInfo> {
    const res = await this.request(
      '/api/llm-config',
      { headers: this.headers() },
      'llm_config',
      CONFIG_REQUEST_TIMEOUT_MS
    );
    const config: LlmConfigInfo = await res.json();
    return config.serverManaged && this.selection ? { ...config, ...this.selection } : config;
  }

  async saveLlmConfig(config: LlmConfigUpdate): Promise<LlmConfigInfo> {
    const res = await this.request(
      '/api/llm-config',
      {
        method: 'POST',
        headers: this.headers(),
        body: JSON.stringify(llmConfigRequestBody(config)),
      },
      'save_llm_config',
      CONFIG_REQUEST_TIMEOUT_MS
    );
    return res.json();
  }

  async listLlmModels(config: LlmConfigUpdate): Promise<LlmModelList> {
    const res = await this.request(
      '/api/llm-config/models',
      {
        method: 'POST',
        headers: this.headers(),
        body: JSON.stringify(llmConfigRequestBody(config)),
      },
      'list_llm_models',
      CONFIG_REQUEST_TIMEOUT_MS
    );
    return res.json();
  }

  async tailnetHosts(): Promise<TailnetHostsInfo> {
    const res = await this.request(
      '/api/llm-config/tailnet-hosts',
      { headers: this.headers() },
      'tailnet_hosts',
      TAILNET_REQUEST_TIMEOUT_MS
    );
    return res.json();
  }

  async testLlmConfig(config: LlmConfigUpdate): Promise<LlmConfigTestResult> {
    const res = await this.request(
      '/api/llm-config/test',
      {
        method: 'POST',
        headers: this.headers(),
        body: JSON.stringify(llmConfigRequestBody(config)),
      },
      'test_llm_config',
      CONFIG_TEST_TIMEOUT_MS
    );
    return res.json();
  }

  async diagnostics(): Promise<DiagnosticsInfo> {
    const res = await this.request('/api/diagnostics', { headers: this.headers() }, 'diagnostics');
    return res.json();
  }

  async exportPdf(request: PdfExportRequest): Promise<Blob> {
    const res = await this.request(
      '/api/export/pdf',
      {
        method: 'POST',
        headers: this.headers({ Accept: 'application/pdf' }),
        body: JSON.stringify(request),
      },
      'export_pdf',
      PDF_EXPORT_TIMEOUT_MS
    );
    return res.blob();
  }

  async extractWorkDocument(file: File): Promise<WorkdocExtractResult> {
    const query = new URLSearchParams({ fileName: file.name });
    const res = await this.request(
      `/api/workdocs/extract?${query}`,
      {
        method: 'POST',
        headers: this.headers({
          Accept: 'application/json',
          'Content-Type': 'application/vnd.openxmlformats-officedocument.wordprocessingml.document',
        }),
        body: file,
      },
      'extract_work_document',
      WORKDOC_EXTRACT_TIMEOUT_MS
    );
    return res.json();
  }

  async exportWorkDocumentDocx(request: WorkdocExportRequest): Promise<Blob> {
    const res = await this.request(
      '/api/workdocs/export/docx',
      {
        method: 'POST',
        headers: this.headers({
          Accept: 'application/vnd.openxmlformats-officedocument.wordprocessingml.document',
        }),
        body: JSON.stringify(request),
      },
      'export_work_document_docx',
      WORKDOC_EXPORT_TIMEOUT_MS
    );
    return res.blob();
  }

  async saveWorkDocumentState<TDocument>(
    document: TDocument
  ): Promise<WorkdocStateResponse<TDocument>> {
    const res = await this.request(
      '/api/workdocs/state',
      {
        method: 'PUT',
        headers: this.headers({ Accept: 'application/json' }),
        body: JSON.stringify({ document }),
      },
      'save_work_document_state',
      WORKDOC_STATE_TIMEOUT_MS
    );
    return res.json();
  }

  async loadWorkDocumentState<TDocument = unknown>(
    id: string
  ): Promise<WorkdocStateResponse<TDocument>> {
    const res = await this.request(
      `/api/workdocs/state/${encodeURIComponent(id)}`,
      { headers: this.headers({ Accept: 'application/json' }) },
      'load_work_document_state',
      WORKDOC_STATE_TIMEOUT_MS
    );
    return res.json();
  }

  async listWorkDocumentStates(): Promise<WorkdocStateListResponse> {
    const res = await this.request(
      '/api/workdocs/state',
      { headers: this.headers({ Accept: 'application/json' }) },
      'list_work_document_states',
      WORKDOC_STATE_TIMEOUT_MS
    );
    return res.json();
  }

  async deleteWorkDocumentState(id: string): Promise<WorkdocDeleteResponse> {
    const res = await this.request(
      `/api/workdocs/state/${encodeURIComponent(id)}`,
      {
        method: 'DELETE',
        headers: this.headers({ Accept: 'application/json' }),
      },
      'delete_work_document_state',
      WORKDOC_STATE_TIMEOUT_MS
    );
    return res.json();
  }

  async fileTree(repo: string, path?: string): Promise<FileTreeNode[]> {
    return (await this.filePage(repo, { path })).files;
  }

  async filePage(repo: string, options: { path?: string; offset?: number; q?: string } = {}): Promise<{ files: FileTreeNode[]; nextOffset: number | null }> {
    const res = await this.request(
      this.apiPath(repo, '/files', { ...options, limit: 500 }),
      { headers: this.headers() }, 'files'
    );
    const data = await res.json();
    return { files: Array.isArray(data?.files) ? data.files : [], nextOffset: data.nextOffset ?? null };
  }

  async source(
    repo: string,
    path: string,
    range?: { start?: number; end?: number }
  ): Promise<SourceContent> {
    const res = await this.request(
      this.apiPath(repo, '/source', { path, start: range?.start, end: range?.end }),
      { headers: this.headers() },
      'source'
    );
    return res.json();
  }

  async symbols(repo: string, q: string, limit = 20): Promise<SymbolSearchResult[]> {
    const res = await this.request(
      this.apiPath(repo, '/symbols', { q, limit }),
      { headers: this.headers() },
      'symbols'
    );
    const data = await res.json();
    return Array.isArray(data?.symbols) ? data.symbols : [];
  }

  async graph(
    repo: string,
    params: {
      zoom?: 'package' | 'module' | 'symbol';
      maxNodes?: number;
      labels?: string;
      filePath?: string;
    } = {}
  ): Promise<GraphPayload> {
    const res = await this.request(
      this.apiPath(repo, '/graph', {
        zoom: params.zoom,
        max_nodes: params.maxNodes,
        labels: params.labels,
        filePath: params.filePath,
      }),
      { headers: this.headers() },
      'graph'
    );
    return res.json();
  }

  async graphNeighborhood(repo: string, nodeId: string, depth = 2): Promise<GraphPayload> {
    const res = await this.request(
      this.apiPath(repo, '/graph/neighborhood', { node_id: nodeId, depth }),
      { headers: this.headers() },
      'graph_neighborhood'
    );
    return res.json();
  }

  /**
   * Invoke an MCP tool by name through the JSON-RPC `tools/call` method.
   * Returns the parsed `result` envelope: `{ content: [...], _meta?: {...} }`.
   * Throws on transport / auth / JSON-RPC error so callers don't need to
   * inspect status fields.
   */
  async callTool<T = McpToolResult>(name: string, args: Record<string, unknown> = {}): Promise<T> {
    const res = await this.request(
      '/mcp',
      {
        method: 'POST',
        headers: this.headers(),
        body: JSON.stringify({
          jsonrpc: '2.0',
          id: Date.now(),
          method: 'tools/call',
          params: { name, arguments: args },
        }),
      },
      `callTool ${name}`
    );

    const envelope = (await res.json()) as JsonRpcResponse<T>;
    if (envelope.error) {
      throw new Error(`callTool ${name}: ${envelope.error.message ?? 'unknown error'}`);
    }
    if (!envelope.result) {
      throw new Error(`callTool ${name}: empty result`);
    }
    return envelope.result;
  }

  async chatStream(
    repo: string,
    question: string,
    history: ChatHistoryMessage[],
    onDelta: (text: string) => void,
    signal?: AbortSignal,
    onToolCall?: (event: ToolCallStreamEvent) => void
  ): Promise<void> {
    const controller = new AbortController();
    const onAbort = () => controller.abort(signal?.reason);
    if (signal?.aborted) onAbort();
    else signal?.addEventListener('abort', onAbort, { once:true });
    try {
    const res = await chatDeadline(() => this.request(
      '/api/chat',
      {
        method: 'POST',
        headers: this.headers({ Accept: 'text/event-stream' }),
        body: JSON.stringify({ question, repo, history, selection: this.selection && { provider: this.selection.provider, model: this.selection.model } }),
        signal: controller.signal,
      },
      'chat'
    ), controller);
    if (!res.body) throw new Error('chat: no response body');

    const reader = res.body.getReader();
    const decoder = new TextDecoder();
    let buffer = '';

    let eventType: string | null = null;
    let dataLines: string[] = [];

    const flush = () => {
      if (dataLines.length === 0) {
        eventType = null;
        return;
      }
      const payload = dataLines.join('\n');
      dataLines = [];
      const ev = eventType;
      eventType = null;

      if (payload === '[DONE]') {
        throw new SseDone();
      }
      if (ev === 'error') {
        throw new ChatStreamError(payload.replace(/^Error:\s*/i, ''));
      }
      if (ev === 'tool_call') {
        try {
          const evt = JSON.parse(payload) as ToolCallStreamEvent;
          onToolCall?.(evt);
        } catch {
          // Ignore malformed tool_call events — they're decorative.
        }
        return;
      }

      try {
        const obj = JSON.parse(payload);
        const text =
          (typeof obj === 'string' && obj) ||
          obj?.delta ||
          obj?.text ||
          obj?.content ||
          obj?.choices?.[0]?.delta?.content ||
          '';
        if (text) onDelta(String(text));
      } catch {
        onDelta(payload);
      }
    };

    try {
      while (true) {
        const { done, value } = await chatDeadline(() => reader.read(), controller);
        if (done) {
          buffer += decoder.decode() + '\n\n';
        } else {
          buffer += decoder.decode(value, { stream: true });
        }

        let nl: number;
        while ((nl = buffer.indexOf('\n')) !== -1) {
          const rawLine = buffer.slice(0, nl).replace(/\r$/, '');
          buffer = buffer.slice(nl + 1);

          if (rawLine === '') {
            flush();
            continue;
          }

          if (rawLine.startsWith(':')) continue;

          const colon = rawLine.indexOf(':');
          const field = colon === -1 ? rawLine : rawLine.slice(0, colon);
          let val = colon === -1 ? '' : rawLine.slice(colon + 1);
          if (val.startsWith(' ')) val = val.slice(1);

          if (field === 'data') dataLines.push(val);
          else if (field === 'event') eventType = val;
        }

        if (done) throw new ChatStreamError('Flux interrompu avant le marqueur de fin.');
      }
    } catch (e) {
      if (e instanceof SseDone) return;
      throw e;
    } finally {
      await reader.cancel().catch(() => undefined);
      reader.releaseLock();
    }
    } finally {
      signal?.removeEventListener('abort', onAbort);
    }
  }
}

async function chatDeadline<T>(operation: () => Promise<T>, controller: AbortController): Promise<T> {
  let timer: ReturnType<typeof setTimeout> | undefined;
  let onAbort: (() => void) | undefined;
  try {
    return await new Promise<T>((resolve, reject) => {
      onAbort = () => reject(new DOMException('Requête annulée', 'AbortError'));
      if (controller.signal.aborted) { onAbort(); return; }
      controller.signal.addEventListener('abort', onAbort, { once:true });
      timer = setTimeout(() => {
        reject(new ChatStreamError('Flux inactif depuis 60 secondes. Vérifie la connexion et réessaie.'));
        controller.abort();
      }, 60_000);
      operation().then(resolve, reject);
    });
  } finally {
    if (timer !== undefined) clearTimeout(timer);
    if (onAbort) controller.signal.removeEventListener('abort', onAbort);
  }
}

class SseDone extends Error {
  constructor() {
    super('done');
    this.name = 'SseDone';
  }
}

function formatErrorBody(body: string): string {
  const trimmed = sanitizeErrorBody(body.trim());
  if (!trimmed) return '';
  const singleLine = trimmed.replace(/\s+/g, ' ');
  const truncated = singleLine.length > 300 ? `${singleLine.slice(0, 300)}...` : singleLine;
  return ` Réponse: ${truncated}`;
}

function sanitizeErrorBody(body: string): string {
  return body
    .replace(/\bBearer\s+[A-Za-z0-9._~+/=-]{8,}/gi, 'Bearer [redacted]')
    .replace(/\bsk-[A-Za-z0-9_-]{12,}\b/g, '[redacted-openai-key]')
    .replace(/\bAIza[A-Za-z0-9_-]{20,}\b/g, '[redacted-google-key]')
    .replace(/\bya29\.[A-Za-z0-9._-]{12,}\b/g, '[redacted-google-token]')
    .replace(
      /\b(api[_-]?key|access[_-]?token|refresh[_-]?token|authorization)(["'\s:=]+)([A-Za-z0-9._~+/=-]{8,})/gi,
      '$1$2[redacted]'
    );
}

export const mcpClient = new MCPClient();

function llmConfigRequestBody(config: LlmConfigUpdate): Record<string, unknown> {
  const body: Record<string, unknown> = {
    provider: config.provider,
    baseUrl: config.baseUrl,
    model: config.model,
    reasoningEffort: config.reasoningEffort,
    maxTokens: config.maxTokens,
  };
  if (config.apiKey !== undefined) {
    body.apiKey = config.apiKey;
  }
  return body;
}
