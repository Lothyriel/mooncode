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

    webSocket.onerror = () => {
      reject(new Error('failed to connect to LuaLS WebSocket'));
    };

    webSocket.onopen = () => {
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

      void client.start();
      reader.onClose(() => {
        void client.stop();
      });

      resolve({
        async dispose() {
          await client.stop();
          webSocket.close();
        }
      });
    };
  });
}
