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

  let setupDefinitionsUrl = setupParams.get('definitionsUrl') ?? '';
  let setupTemplateUrl = setupParams.get('templateUrl') ?? '';
  let setupError = '';
  let creating = false;

  let editorElement: HTMLDivElement;
  let editor: LuaEditorHandle | undefined;
  let lsp: LspHandle | undefined;
  let diagnostics: Diagnostic[] = [];
  let expired = false;
  let loadState = route.mode === 'editor' ? 'Loading snippet...' : '';
  let saveState = 'Saved';
  let lspState = 'LSP idle';
  let localSaveTimer: ReturnType<typeof setTimeout> | undefined;
  let remoteSaveTimer: ReturnType<typeof setTimeout> | undefined;

  onMount(() => {
    if (mode === 'editor') {
      void loadEditor();
    }

    if (mode === 'setup' && embed && setupDefinitionsUrl && setupTemplateUrl) {
      void submitSetup();
    }

    const onMessage = (event: MessageEvent) => {
      if (!embed || typeof event.data !== 'object' || !isAllowedParentOrigin(event.origin)) {
        return;
      }

      parentTargetOrigin = event.origin;

      if (event.data?.type === 'mooncode:set-source' && typeof event.data.source === 'string') {
        editor?.setValue(event.data.source);
      }

      if (event.data?.type === 'mooncode:get-source') {
        postToParent({
          type: 'mooncode:changed',
          snippetId,
          source: editor?.getValue() ?? source
        });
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

    try {
      requireHttpsUrl(setupDefinitionsUrl, 'Definitions URL');
      requireHttpsUrl(setupTemplateUrl, 'Template URL');
      creating = true;

      const response = await createSnippet({
        definitionsUrl: setupDefinitionsUrl,
        templateUrl: setupTemplateUrl
      });

      window.location.assign(`/editor/${response.id}${embed ? '?embed=true' : ''}`);
    } catch (error) {
      setupError = errorMessage(error);
    } finally {
      creating = false;
    }
  }

  async function loadEditor(): Promise<void> {
    const local = getLocalByRemoteId(snippetId);

    try {
      const remote = await getSnippet(snippetId);
      definitionsUrl = remote.definitionsUrl;
      source = local?.source ?? remote.source;
      upsertLocalForRemote(snippetId, source, definitionsUrl);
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
      definitionsUrl: local.definitionsUrl,
      source: local.source
    });

    replaceRemoteId(oldSnippetId, response.id);
    snippetId = response.id;
    definitionsUrl = local.definitionsUrl;
    source = local.source;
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
    diagnostics = editor.getDiagnostics();
    editor.onDiagnosticsChanged((nextDiagnostics) => {
      diagnostics = nextDiagnostics;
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
    } catch (error) {
      lspState = `LSP unavailable: ${errorMessage(error)}`;
    }
  }

  function handleSourceChanged(nextSource: string): void {
    source = nextSource;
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
    if (!snippetId || !definitionsUrl) {
      return;
    }

    upsertLocalForRemote(snippetId, source, definitionsUrl);
    saveState = 'Saved locally';
  }

  async function saveRemote(): Promise<void> {
    if (!snippetId || !definitionsUrl) {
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

    const response = await recoverSnippet({ definitionsUrl, source });
    replaceRemoteId(oldSnippetId, response.id);
    snippetId = response.id;
    upsertLocalForRemote(snippetId, source, definitionsUrl);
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
    if (!embed || window.parent === window || !parentTargetOrigin) {
      return;
    }

    window.parent.postMessage(message, parentTargetOrigin);
  }

  function replaceEditorUrl(nextSnippetId: string): void {
    const url = new URL(window.location.href);
    url.pathname = `/editor/${nextSnippetId}`;

    if (embed) {
      url.searchParams.set('embed', 'true');
    }

    window.history.replaceState(null, '', url);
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
    if (!embed) {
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

  function requireHttpsUrl(value: string, label: string): void {
    const url = new URL(value);

    if (url.protocol !== 'https:') {
      throw new Error(`${label} must use HTTPS`);
    }
  }

  function errorMessage(error: unknown): string {
    return error instanceof Error ? error.message : 'Unexpected error';
  }
</script>

<svelte:head>
  <title>Mooncode</title>
</svelte:head>

{#if mode === 'setup'}
  <main class="setup-page">
    <form class="setup-card" onsubmit={(event) => { event.preventDefault(); void submitSetup(); }}>
      <div>
        <p class="eyebrow">Standalone Lua workspace</p>
        <h1>Create Lua editor</h1>
      </div>

      <label>
        <span>Definitions URL</span>
        <input
          bind:value={setupDefinitionsUrl}
          placeholder="https://example.com/api.d.lua"
          required
          type="url"
        />
      </label>

      <label>
        <span>Template URL</span>
        <input
          bind:value={setupTemplateUrl}
          placeholder="https://example.com/template.lua"
          required
          type="url"
        />
      </label>

      {#if setupError}
        <p class="error-text">{setupError}</p>
      {/if}

      <button disabled={creating} type="submit">{creating ? 'Creating...' : 'Create editor'}</button>
    </form>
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
