import { MonacoLanguageClient } from 'monaco-languageclient';
import { CloseAction, ErrorAction, type MessageTransports } from 'vscode-languageclient/browser.js';
import { toSocket, WebSocketMessageReader, WebSocketMessageWriter } from 'vscode-ws-jsonrpc';
import { lspWebSocketUrl } from './api';

type JsonValue = boolean | null | number | string | JsonValue[] | { [key: string]: JsonValue };

export interface LspHandle {
  dispose(): Promise<void>;
}

export function connectLuaLanguageServer(sessionId: string): Promise<LspHandle> {
  return new Promise((resolve, reject) => {
    const webSocket = new WebSocket(lspWebSocketUrl(sessionId));
    let settled = false;

    webSocket.onerror = () => {
      if (!settled) {
        settled = true;
        reject(new Error('failed to connect to LuaLS WebSocket'));
      }
    };

    webSocket.onclose = (event) => {
      if (!settled) {
        settled = true;
        reject(new Error(`LuaLS WebSocket closed: code ${event.code}${event.reason ? `, ${event.reason}` : ''}`));
      }
    };

    webSocket.onopen = async () => {
      const socket = toSocket(webSocket);
      const reader = new WebSocketMessageReader(socket);
      const writer = new WebSocketMessageWriter(socket);
      const client = new MonacoLanguageClient({
        clientOptions: {
          documentSelector: [{ language: 'lua', scheme: 'file' }],
          errorHandler: {
            closed: () => ({ action: CloseAction.DoNotRestart }),
            error: () => ({ action: ErrorAction.Continue })
          },
          initializationOptions: { locale: 'en-us' },
          middleware: {
            workspace: {
              configuration: (params) => params.items.map((item) => configurationForSection(item.section)),
              didChangeConfiguration: async () => {
                // LuaLS may register for VSCode settings. The browser shell has no real VSCode
                // settings store, so avoid pushing malformed defaults back into LuaLS.
              }
            }
          }
        },
        messageTransports: { reader, writer } satisfies MessageTransports,
        name: 'LuaLS'
      });

      const stopClient = async () => {
        try {
          await client.stop();
        } catch {
          // The language client can close while still starting if LuaLS exits early.
        }
      };

      reader.onClose(() => {
        void stopClient();
      });

      try {
        await client.start();
        settled = true;

        resolve({
          async dispose() {
            await stopClient();
            webSocket.close();
          }
        });
      } catch (error) {
        settled = true;
        webSocket.close();
        reject(error instanceof Error ? error : new Error('LuaLS client failed to start'));
      }
    };
  });
}

const luaLsConfiguration: JsonValue = {
  Lua: {
    completion: {
      callSnippet: 'Disable',
      enable: true,
      keywordSnippet: 'Disable'
    },
    diagnostics: {
      enable: true
    },
    runtime: {
      version: 'Lua 5.4'
    },
    workspace: {
      checkThirdParty: false,
      library: ['file:///workspace/api.d.lua']
    }
  },
  editor: {
    acceptSuggestionOnEnter: 'on',
    semanticHighlighting: {
      enabled: true
    }
  },
  files: {
    associations: {},
    exclude: {}
  }
};

function configurationForSection(section: string | undefined): JsonValue {
  if (!section) {
    return luaLsConfiguration;
  }

  let value = luaLsConfiguration;

  for (const part of section.split('.')) {
    if (!isJsonObject(value) || !(part in value)) {
      return null;
    }

    value = value[part];
  }

  return value;
}

function isJsonObject(value: JsonValue): value is { [key: string]: JsonValue } {
  return value !== null && typeof value === 'object' && !Array.isArray(value);
}
