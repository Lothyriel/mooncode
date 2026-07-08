import EditorWorker from 'monaco-editor/esm/vs/editor/editor.worker?worker';
import * as monaco from 'monaco-editor/esm/vs/editor/editor.api';
import { initServices } from 'monaco-languageclient/vscode/services';

const modelUri = monaco.Uri.parse('file:///workspace/main.lua');
let servicesReady: Promise<boolean | undefined> | undefined;
let luaLanguageReady = false;

configureMonacoEnvironment();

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

export function initializeLuaEditorServices(): Promise<boolean | undefined> {
  servicesReady ??= initServices(
    {},
    {
      caller: 'mooncode',
      monacoWorkerFactory: configureMonacoEnvironment
    }
  );

  return servicesReady;
}

export async function createLuaEditor(
  container: HTMLElement,
  source: string,
  onChange: (source: string) => void
): Promise<LuaEditorHandle> {
  registerLuaLanguage();

  const modelRef = await monaco.editor.createModelReference(modelUri, source);
  const model = modelRef.object.textEditorModel;

  if (!model) {
    modelRef.dispose();
    throw new Error('Could not create Mooncode editor model');
  }

  monaco.editor.setModelLanguage(model, 'lua');

  if (model.getValue() !== source) {
    model.setValue(source);
  }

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
      modelRef.dispose();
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

function configureMonacoEnvironment(): void {
  self.MonacoEnvironment = {
    ...(self.MonacoEnvironment ?? {}),
    getWorker() {
      return new EditorWorker();
    }
  };
}

function registerLuaLanguage(): void {
  if (luaLanguageReady) {
    return;
  }

  if (!monaco.languages.getLanguages().some((language) => language.id === 'lua')) {
    monaco.languages.register({ extensions: ['.lua'], id: 'lua' });
  }

  monaco.languages.setLanguageConfiguration('lua', {
    autoClosingPairs: [
      { open: '{', close: '}' },
      { open: '[', close: ']' },
      { open: '(', close: ')' },
      { open: '"', close: '"', notIn: ['string', 'comment'] },
      { open: "'", close: "'", notIn: ['string', 'comment'] }
    ],
    brackets: [
      ['{', '}'],
      ['[', ']'],
      ['(', ')']
    ],
    comments: {
      blockComment: ['--[[', ']]'],
      lineComment: '--'
    },
    surroundingPairs: [
      { open: '{', close: '}' },
      { open: '[', close: ']' },
      { open: '(', close: ')' },
      { open: '"', close: '"' },
      { open: "'", close: "'" }
    ]
  });

  monaco.languages.setMonarchTokensProvider('lua', {
    brackets: [
      { open: '{', close: '}', token: 'delimiter.curly' },
      { open: '[', close: ']', token: 'delimiter.square' },
      { open: '(', close: ')', token: 'delimiter.parenthesis' }
    ],
    builtins: [
      '_G',
      '_VERSION',
      'assert',
      'collectgarbage',
      'coroutine',
      'debug',
      'dofile',
      'error',
      'getmetatable',
      'io',
      'ipairs',
      'load',
      'loadfile',
      'math',
      'next',
      'os',
      'package',
      'pairs',
      'pcall',
      'print',
      'rawequal',
      'rawget',
      'rawlen',
      'rawset',
      'require',
      'select',
      'setmetatable',
      'string',
      'table',
      'tonumber',
      'tostring',
      'type',
      'utf8',
      'xpcall'
    ],
    defaultToken: '',
    keywords: [
      'and',
      'break',
      'do',
      'else',
      'elseif',
      'end',
      'false',
      'for',
      'function',
      'goto',
      'if',
      'in',
      'local',
      'nil',
      'not',
      'or',
      'repeat',
      'return',
      'then',
      'true',
      'until',
      'while'
    ],
    operators: [
      '+',
      '-',
      '*',
      '/',
      '%',
      '^',
      '#',
      '==',
      '~=',
      '<=',
      '>=',
      '<',
      '>',
      '=',
      '(',
      ')',
      '{',
      '}',
      '[',
      ']',
      '::',
      ';',
      ':',
      ',',
      '.',
      '..',
      '...'
    ],
    symbols: /[=><~:+\-*\/%^#.,;]+/,
    tokenPostfix: '.lua',
    tokenizer: {
      comment: [
        [/[^\]]+/, 'comment'],
        [/\]\]/, 'comment', '@pop'],
        [/./, 'comment']
      ],
      root: [
        { include: '@whitespace' },
        [/[a-zA-Z_]\w*/, { cases: { '@builtins': 'type.identifier', '@keywords': 'keyword', '@default': 'identifier' } }],
        [/0[xX][0-9a-fA-F]+/, 'number.hex'],
        [/\d+\.\d+([eE][\-+]?\d+)?/, 'number.float'],
        [/\d+([eE][\-+]?\d+)?/, 'number'],
        [/"/, 'string', '@stringDouble'],
        [/'/, 'string', '@stringSingle'],
        [/\[\[/, 'string', '@stringLong'],
        [/[{}()[\]]/, '@brackets'],
        [/@symbols/, { cases: { '@operators': 'operator', '@default': 'delimiter' } }]
      ],
      stringDouble: [
        [/[^\\"]+/, 'string'],
        [/\\./, 'string.escape'],
        [/"/, 'string', '@pop']
      ],
      stringLong: [
        [/[^\]]+/, 'string'],
        [/\]\]/, 'string', '@pop'],
        [/./, 'string']
      ],
      stringSingle: [
        [/[^\\']+/, 'string'],
        [/\\./, 'string.escape'],
        [/'/, 'string', '@pop']
      ],
      whitespace: [
        [/[ \t\r\n]+/, 'white'],
        [/--\[\[/, 'comment', '@comment'],
        [/--.*$/, 'comment']
      ]
    }
  });

  luaLanguageReady = true;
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
