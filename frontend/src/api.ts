export interface CreateSnippetRequest {
  definitionsUrl?: string;
  templateUrl?: string;
}

export interface RecoverSnippetRequest {
  definitionsUrl?: string;
  source: string;
}

export interface SnippetResponse {
  definitionsUrl?: string | null;
  source: string;
}

export interface CreateSnippetResponse {
  id: string;
}

export interface CreateSessionResponse {
  sessionId: string;
}

export class ApiError extends Error {
  constructor(
    readonly status: number,
    message: string
  ) {
    super(message);
    this.name = 'ApiError';
  }
}

export async function createSnippet(request: CreateSnippetRequest): Promise<CreateSnippetResponse> {
  return requestJson('/api/snippets', {
    body: JSON.stringify(request),
    method: 'POST'
  });
}

export async function recoverSnippet(request: RecoverSnippetRequest): Promise<CreateSnippetResponse> {
  return requestJson('/api/snippets/recover', {
    body: JSON.stringify(request),
    method: 'POST'
  });
}

export async function getSnippet(snippetId: string): Promise<SnippetResponse> {
  return requestJson(`/api/snippets/${encodeURIComponent(snippetId)}`);
}

export async function updateSnippet(snippetId: string, source: string): Promise<void> {
  await requestRaw(`/api/snippets/${encodeURIComponent(snippetId)}`, {
    body: JSON.stringify({ source }),
    method: 'PUT'
  });
}

export async function createSession(snippetId: string): Promise<CreateSessionResponse> {
  return requestJson('/api/sessions', {
    body: JSON.stringify({ snippetId }),
    method: 'POST'
  });
}

export function lspWebSocketUrl(sessionId: string): string {
  const protocol = window.location.protocol === 'https:' ? 'wss:' : 'ws:';
  return `${protocol}//${window.location.host}/api/sessions/${encodeURIComponent(sessionId)}/lsp`;
}

async function requestJson<T>(url: string, init: RequestInit = {}): Promise<T> {
  const response = await requestRaw(url, init);
  return response.json() as Promise<T>;
}

async function requestRaw(url: string, init: RequestInit = {}): Promise<Response> {
  const response = await fetch(url, {
    ...init,
    headers: {
      'content-type': 'application/json',
      ...init.headers
    }
  });

  if (!response.ok) {
    throw new ApiError(response.status, await responseError(response));
  }

  return response;
}

async function responseError(response: Response): Promise<string> {
  try {
    const body = (await response.json()) as { error?: string };
    return body.error || `HTTP ${response.status}`;
  } catch {
    return `HTTP ${response.status}`;
  }
}
