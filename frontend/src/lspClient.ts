import { MonacoLanguageClient } from 'monaco-languageclient';
import { CloseAction, ErrorAction, type MessageTransports } from 'vscode-languageclient/browser.js';
import { toSocket, WebSocketMessageReader, WebSocketMessageWriter } from 'vscode-ws-jsonrpc';
import { lspWebSocketUrl } from './api';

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
          documentSelector: ['lua'],
          errorHandler: {
            closed: () => ({ action: CloseAction.DoNotRestart }),
            error: () => ({ action: ErrorAction.Continue })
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
