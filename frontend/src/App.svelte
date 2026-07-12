<script lang="ts">
  import { onMount, tick } from 'svelte';
  import {
    ApiError,
    createSession,
    createSnippet,
    getSnippet,
    recoverSnippet,
    updateSnippet
  } from './api';
  import {
    createLuaEditor,
    initializeLuaEditorServices,
    type Diagnostic,
    type LuaEditorHandle
  } from './editor';
  import { connectLuaLanguageServer, type LspHandle } from './lspClient';
  import {
    getLocalByRemoteId,
    getLocalSnippets,
    replaceRemoteId,
    upsertLocalForRemote,
    type LocalSnippet
  } from './storage';

  type Route =
    | { embed: boolean; mode: 'editor'; snippetId: string }
    | { embed: boolean; mode: 'setup' };

  const route = parseRoute();
  const setupParams = new URLSearchParams(window.location.search);

  let mode = route.mode;
  let embed = route.embed;
  let snippetId = route.mode === 'editor' ? route.snippetId : '';
  let parentTargetOrigin = resolveInitialParentOrigin();
  let definitionsUrl = '';
  let source = '';
  let initialSource = '';

  let setupDefinitionsUrl = setupParams.get('definitionsUrl')?.trim() ?? '';
  let setupTemplateUrl = setupParams.get('templateUrl')?.trim() ?? '';
  let setupError = '';
  let creating = false;
  let localSnippets: LocalSnippet[] = [];

  let editorElement: HTMLDivElement;
  let editor: LuaEditorHandle | undefined;
  let pendingParentSource: string | undefined;
  let lsp: LspHandle | undefined;
  let diagnostics: Diagnostic[] = [];
  let validationState: 'pending' | 'valid' | 'invalid' | 'unavailable' = 'pending';
  let expired = false;
  let loadState = route.mode === 'editor' ? 'Loading snippet...' : '';
  let saveState = 'Saved';
  let lspState = 'LSP idle';
  let localSaveTimer: ReturnType<typeof setTimeout> | undefined;
  let remoteSaveTimer: ReturnType<typeof setTimeout> | undefined;

  onMount(() => {
    if (mode === 'editor') {
      void loadEditor();
    } else if (setupDefinitionsUrl || setupTemplateUrl) {
      void submitSetup();
    } else {
      localSnippets = getLocalSnippets().filter((snippet) => snippet.remoteId).slice(0, 10);
    }

    const onMessage = (event: MessageEvent) => {
      const expectedSource = embed ? window.parent : window.opener;
      if (typeof event.data !== 'object' || event.source !== expectedSource || !isAllowedParentOrigin(event.origin)) {
        return;
      }

      parentTargetOrigin = event.origin;

      if (event.data?.type === 'mooncode:set-source' && typeof event.data.source === 'string') {
        if (editor) {
          editor.setValue(event.data.source);
        } else {
          pendingParentSource = event.data.source;
        }
      }

      if (event.data?.type === 'mooncode:get-source') {
        postToParent({
          type: 'mooncode:changed',
          snippetId,
          source: editor?.getValue() ?? source
        });
      }

      if (event.data?.type === 'mooncode:validate') {
        postValidation();
      }
    };

    window.addEventListener('message', onMessage);

    return () => {
      window.removeEventListener('message', onMessage);
      clearTimers();
      editor?.dispose();
      void lsp?.dispose();
    };
  });

  async function submitSetup(): Promise<void> {
    setupError = '';
    creating = true;

    try {
      const response = await createSnippet({
        definitionsUrl: optionalString(setupDefinitionsUrl),
        templateUrl: optionalString(setupTemplateUrl)
      });

      window.location.assign(newEditorUrl(response.id));
    } catch (error) {
      setupError = errorMessage(error);
      creating = false;
    }
  }

  async function loadEditor(): Promise<void> {
    const local = getLocalByRemoteId(snippetId);

    try {
      const remote = await getSnippet(snippetId);
      definitionsUrl = remote.definitionsUrl ?? '';
      source = remote.source;
      initialSource = remote.source;
      await mountEditor();
    } catch (error) {
      if (error instanceof ApiError && error.status === 404) {
        if (local) {
          await recoverFromLocal(local);
          return;
        }

        expired = true;
        loadState = 'Snippet expired';
        return;
      }

      loadState = errorMessage(error);
    }
  }

  async function recoverFromLocal(local: LocalSnippet): Promise<void> {
    const oldSnippetId = snippetId;
    loadState = 'Recovering expired snippet...';

    const response = await recoverSnippet({
      definitionsUrl: optionalString(local.definitionsUrl),
      source: local.source
    });

    replaceRemoteId(oldSnippetId, response.id);
    snippetId = response.id;
    definitionsUrl = local.definitionsUrl ?? '';
    source = local.source;
    initialSource = local.source;
    replaceEditorUrl(response.id);
    postToParent({
      type: 'mooncode:snippet-replaced',
      newSnippetId: response.id,
      oldSnippetId
    });
    await mountEditor();
  }

  async function mountEditor(): Promise<void> {
    await tick();
    editor?.dispose();
    await lsp?.dispose();

    await initializeLuaEditorServices();
    editor = await createLuaEditor(editorElement, source, handleSourceChanged);
    if (pendingParentSource !== undefined) {
      source = pendingParentSource;
      editor.setValue(pendingParentSource);
      pendingParentSource = undefined;
    }
    diagnostics = editor.getDiagnostics();
    editor.onDiagnosticsChanged((nextDiagnostics) => {
      diagnostics = nextDiagnostics;
      publishValidation();
    });

    loadState = 'Editor ready';
    void startLsp();
  }

  async function startLsp(): Promise<void> {
    try {
      lspState = 'Starting LSP...';
      const session = await createSession(snippetId);
      lsp = await connectLuaLanguageServer(session.sessionId);
      lspState = 'LSP Ready';
      postToParent({ type: 'mooncode:lsp-state', state: 'ready' });
      publishValidation();
    } catch (error) {
      lspState = `LSP unavailable: ${errorMessage(error)}`;
      validationState = 'unavailable';
      postToParent({ type: 'mooncode:lsp-state', state: 'unavailable' });
      publishValidation();
    }
  }

  function handleSourceChanged(nextSource: string): void {
    source = nextSource;
    validationState = 'pending';
    saveState = 'Changed';
    postToParent({ type: 'mooncode:changed', snippetId, source });

    if (localSaveTimer) {
      clearTimeout(localSaveTimer);
    }

    if (remoteSaveTimer) {
      clearTimeout(remoteSaveTimer);
    }

    localSaveTimer = setTimeout(saveLocal, 300);
    remoteSaveTimer = setTimeout(() => {
      void saveRemote();
    }, 1000);
  }

  function saveLocal(): void {
    if (!snippetId || source === initialSource) {
      return;
    }

    upsertLocalForRemote(snippetId, source, optionalString(definitionsUrl));
    saveState = 'Saved locally';
  }

  async function saveRemote(): Promise<void> {
    if (!snippetId) {
      return;
    }

    saveLocal();

    try {
      await updateSnippet(snippetId, source);
      saveState = 'Saved';
      postToParent({ type: 'mooncode:saved', snippetId, source });
    } catch (error) {
      if (error instanceof ApiError && error.status === 404) {
        await recoverCurrentSnippet();
        return;
      }

      saveState = `Remote save failed: ${errorMessage(error)}`;
    }
  }

  async function recoverCurrentSnippet(): Promise<void> {
    const oldSnippetId = snippetId;
    saveState = 'Recovering expired snippet...';

    const response = await recoverSnippet({ definitionsUrl: optionalString(definitionsUrl), source });
    replaceRemoteId(oldSnippetId, response.id);
    snippetId = response.id;
    upsertLocalForRemote(snippetId, source, optionalString(definitionsUrl));
    replaceEditorUrl(response.id);
    saveState = 'Saved';
    postToParent({
      type: 'mooncode:snippet-replaced',
      newSnippetId: response.id,
      oldSnippetId
    });
    postToParent({ type: 'mooncode:saved', snippetId, source });
  }

  function postToParent(message: Record<string, unknown>): void {
    const target = embed ? window.parent : window.opener;
    if (!target || target === window || !parentTargetOrigin) {
      return;
    }

    target.postMessage(message, parentTargetOrigin);
  }

  function publishValidation(): void {
    if (lspState === 'LSP Ready') {
      validationState = diagnostics.some((diagnostic) => diagnostic.severity === 'Error')
        ? 'invalid'
        : 'valid';
    }
    postValidation();
  }

  function postValidation(): void {
    postToParent({
      type: 'mooncode:validation',
      snippetId,
      source: editor?.getValue() ?? source,
      diagnostics,
      state: validationState
    });
  }

  function replaceEditorUrl(nextSnippetId: string): void {
    const url = new URL(window.location.href);
    url.pathname = `/editor/${nextSnippetId}`;

    if (embed) {
      url.searchParams.set('embed', 'true');
    }

    window.history.replaceState(null, '', url);
  }

  function newEditorUrl(nextSnippetId: string): string {
    const url = new URL(`/editor/${nextSnippetId}`, window.location.origin);

    if (embed) {
      url.searchParams.set('embed', 'true');

      const parentOrigin = setupParams.get('parentOrigin');
      if (parentOrigin) {
        url.searchParams.set('parentOrigin', parentOrigin);
      }
    }

    return `${url.pathname}${url.search}`;
  }

  function clearTimers(): void {
    if (localSaveTimer) {
      clearTimeout(localSaveTimer);
    }

    if (remoteSaveTimer) {
      clearTimeout(remoteSaveTimer);
    }
  }

  function parseRoute(): Route {
    const parts = window.location.pathname.replace(/\/+$/, '').split('/').filter(Boolean);
    const embed = new URLSearchParams(window.location.search).get('embed') === 'true';

    if (parts[0] === 'editor' && parts[1]) {
      return { embed, mode: 'editor', snippetId: parts[1] };
    }

    return { embed, mode: 'setup' };
  }

  function resolveInitialParentOrigin(): string {
    if (!embed && !window.opener) {
      return window.location.origin;
    }

    const params = new URLSearchParams(window.location.search);
    const queryOrigin = normalizeOrigin(params.get('parentOrigin'));
    const envOrigin = normalizeOrigin(import.meta.env.VITE_ALLOWED_PARENT_ORIGIN || null);
    const referrerOrigin = normalizeOrigin(document.referrer || null);

    return queryOrigin || envOrigin || referrerOrigin || '';
  }

  function isAllowedParentOrigin(origin: string): boolean {
    if (!origin) {
      return false;
    }

    if (!parentTargetOrigin) {
      return true;
    }

    return origin === parentTargetOrigin;
  }

  function normalizeOrigin(value: string | null): string {
    if (!value || value === '*') {
      return '';
    }

    try {
      return new URL(value).origin;
    } catch {
      return '';
    }
  }

  function errorMessage(error: unknown): string {
    return error instanceof Error ? error.message : 'Unexpected error';
  }

  function optionalString(value: string | undefined): string | undefined {
    const trimmed = value?.trim() ?? '';
    return trimmed || undefined;
  }

  function snippetPreview(snippet: LocalSnippet): string {
    const preview = snippet.source
      .split(/\r?\n/)
      .map((line) => line.trim())
      .find(Boolean);

    return preview || 'Empty Lua script';
  }

  function formatUpdatedAt(timestamp: number): string {
    return new Intl.DateTimeFormat(undefined, {
      dateStyle: 'medium',
      timeStyle: 'short'
    }).format(new Date(timestamp));
  }
</script>

<svelte:head>
  <title>Mooncode</title>
</svelte:head>

{#if mode === 'setup'}
  <main class="setup-page">
    <section class="setup-card home-card">
      <div>
        <p class="eyebrow">Mooncode</p>
        <h1>Your Lua sessions</h1>
        <p class="home-intro">Pick up where you left off or start a new script.</p>
      </div>

      <button class="new-session-button" disabled={creating} type="button" onclick={() => void submitSetup()}>
        {creating ? 'Creating...' : 'New session'}
      </button>

      {#if setupError}
        <p class="error-text">{setupError}</p>
      {/if}

      {#if localSnippets.length > 0}
        <div class="session-list">
          <p class="section-label">Recent sessions</p>
          {#each localSnippets as snippet}
            <a class="session-card" href={`/editor/${encodeURIComponent(snippet.remoteId ?? snippet.localId)}`}>
              <div class="session-card-header">
                <strong>{formatUpdatedAt(snippet.updatedAt)}</strong>
                <span>{snippet.source.split(/\r?\n/).length} lines</span>
              </div>
              <code>{snippetPreview(snippet)}</code>
            </a>
          {/each}
        </div>
      {:else}
        <p class="empty-sessions">Your saved sessions will appear here automatically.</p>
      {/if}
    </section>
  </main>
{:else if expired}
  <main class="expired-page">
    <section class="setup-card compact-card">
      <p class="eyebrow">Snippet expired</p>
      <h1>This snippet is no longer available</h1>
      <p>No local copy was found in this browser, so the snippet cannot be recovered.</p>
      <a href="/editor">Create a new editor</a>
    </section>
  </main>
{:else}
  <main class:embed class="editor-page">
    {#if !embed}
      <header class="page-header">
        <div>
          <p class="eyebrow">Mooncode</p>
          <h1>Single-file Lua editor</h1>
        </div>
        <div class="status-pill">{saveState} / {lspState}</div>
      </header>
    {/if}

    <section class="editor-card">
      <div class="editor-toolbar">
        <strong>Mooncode</strong>
        <span>{loadState}</span>
        <span>{saveState}</span>
        <span>{lspState}</span>
      </div>

      <div class="monaco-host" bind:this={editorElement}></div>

      <section class="diagnostics-panel">
        <div class="diagnostics-title">Diagnostics</div>
        {#if diagnostics.length === 0}
          <p>No diagnostics.</p>
        {:else}
          {#each diagnostics as diagnostic}
            <div class="diagnostic-item">
              <strong>{diagnostic.severity}</strong>
              <span>Line {diagnostic.startLineNumber}:{diagnostic.startColumn}</span>
              <p>{diagnostic.message}</p>
            </div>
          {/each}
        {/if}
      </section>
    </section>
  </main>
{/if}
