import EditorWorker from 'monaco-editor/esm/vs/editor/editor.worker?worker';
import 'monaco-editor/esm/vs/basic-languages/lua/lua.contribution';
import * as monaco from 'monaco-editor/esm/vs/editor/editor.api';

const modelUri = monaco.Uri.parse('file:///workspace/main.lua');

self.MonacoEnvironment = {
  getWorker() {
    return new EditorWorker();
  }
};

export interface Diagnostic {
  endColumn: number;
  endLineNumber: number;
  message: string;
  severity: string;
  startColumn: number;
  startLineNumber: number;
}

export interface LuaEditorHandle {
  dispose(): void;
  getDiagnostics(): Diagnostic[];
  getValue(): string;
  onDiagnosticsChanged(callback: (diagnostics: Diagnostic[]) => void): { dispose(): void };
  setValue(source: string): void;
}

export function createLuaEditor(
  container: HTMLElement,
  source: string,
  onChange: (source: string) => void
): LuaEditorHandle {
  monaco.editor.getModel(modelUri)?.dispose();

  const model = monaco.editor.createModel(source, 'lua', modelUri);
  const editor = monaco.editor.create(container, {
    automaticLayout: true,
    fontLigatures: true,
    fontSize: 14,
    language: 'lua',
    minimap: { enabled: false },
    model,
    padding: { bottom: 18, top: 18 },
    scrollBeyondLastLine: false,
    smoothScrolling: true,
    tabSize: 2,
    theme: 'vs-dark'
  });

  const changeDisposable = model.onDidChangeContent(() => {
    onChange(model.getValue());
  });

  return {
    dispose() {
      changeDisposable.dispose();
      editor.dispose();
      model.dispose();
    },
    getDiagnostics() {
      return diagnosticsForModel(model);
    },
    getValue() {
      return model.getValue();
    },
    onDiagnosticsChanged(callback) {
      return monaco.editor.onDidChangeMarkers((resources) => {
        if (resources.some((resource) => resource.toString() === model.uri.toString())) {
          callback(diagnosticsForModel(model));
        }
      });
    },
    setValue(nextSource: string) {
      if (model.getValue() !== nextSource) {
        model.setValue(nextSource);
      }
    }
  };
}

function diagnosticsForModel(model: monaco.editor.ITextModel): Diagnostic[] {
  return monaco.editor.getModelMarkers({ resource: model.uri }).map((marker) => ({
    endColumn: marker.endColumn,
    endLineNumber: marker.endLineNumber,
    message: marker.message,
    severity: severityName(marker.severity),
    startColumn: marker.startColumn,
    startLineNumber: marker.startLineNumber
  }));
}

function severityName(severity: monaco.MarkerSeverity): string {
  switch (severity) {
    case monaco.MarkerSeverity.Error:
      return 'Error';
    case monaco.MarkerSeverity.Warning:
      return 'Warning';
    case monaco.MarkerSeverity.Info:
      return 'Info';
    default:
      return 'Hint';
  }
}
