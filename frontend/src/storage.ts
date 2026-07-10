export interface LocalSnippet {
  definitionsUrl?: string;
  localId: string;
  remoteId?: string;
  source: string;
  updatedAt: number;
}

const STORAGE_KEY = 'mooncode:snippets';

export function getLocalSnippets(): LocalSnippet[] {
  return readSnippets().sort((left, right) => right.updatedAt - left.updatedAt);
}

export function getLocalByRemoteId(remoteId: string): LocalSnippet | undefined {
  return readSnippets().find((snippet) => snippet.remoteId === remoteId);
}

export function upsertLocalForRemote(
  remoteId: string,
  source: string,
  definitionsUrl?: string
): LocalSnippet {
  const snippets = readSnippets();
  const existing = snippets.find((snippet) => snippet.remoteId === remoteId);
  const updatedAt = Date.now();

  if (existing) {
    existing.source = source;
    existing.definitionsUrl = definitionsUrl;
    existing.updatedAt = updatedAt;
    writeSnippets(snippets);
    return existing;
  }

  const snippet: LocalSnippet = {
    definitionsUrl,
    localId: createLocalId(),
    remoteId,
    source,
    updatedAt
  };

  snippets.push(snippet);
  writeSnippets(snippets);
  return snippet;
}

export function replaceRemoteId(oldRemoteId: string, newRemoteId: string): void {
  const snippets = readSnippets();
  const existing = snippets.find((snippet) => snippet.remoteId === oldRemoteId);

  if (existing) {
    existing.remoteId = newRemoteId;
    existing.updatedAt = Date.now();
    writeSnippets(snippets);
  }
}

function readSnippets(): LocalSnippet[] {
  const raw = window.localStorage.getItem(STORAGE_KEY);
  if (!raw) {
    return [];
  }

  try {
    const parsed = JSON.parse(raw) as LocalSnippet[];
    return Array.isArray(parsed) ? parsed : [];
  } catch {
    return [];
  }
}

function writeSnippets(snippets: LocalSnippet[]): void {
  window.localStorage.setItem(STORAGE_KEY, JSON.stringify(snippets));
}

function createLocalId(): string {
  if ('randomUUID' in crypto) {
    return crypto.randomUUID();
  }

  return `${Date.now().toString(36)}-${Math.random().toString(36).slice(2)}`;
}
