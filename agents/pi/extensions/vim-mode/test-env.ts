// The package root exports KeybindingsManager as a type only.

import {
    Editor,
    type EditorTheme,
    type Terminal,
    TuiMainScreen,
} from '@earendil-works/pi-tui';

import { EditorPort } from './editor-port.ts';
import { KeybindingsManager } from './node_modules/@earendil-works/pi-coding-agent/dist/core/keybindings.js';
import { VimEditor } from './vim-editor.ts';

class NullTerminal implements Terminal {
    columns = 80;
    rows = 24;
    kittyProtocolActive = false;
    start(): void {}
    stop(): void {}
    async drainInput(): Promise<void> {}
    write(): void {}
    moveBy(): void {}
    hideCursor(): void {}
    showCursor(): void {}
    clearLine(): void {}
    clearFromCursor(): void {}
    clearScreen(): void {}
    setTitle(): void {}
    setProgress(): void {}
    setProgramStatus(): void {}
}

class StubTui extends TuiMainScreen {
    override requestRender(): void {}
}

const identity = (s: string): string => s;
const theme: EditorTheme = {
    borderColor: identity,
    selectList: {
        selectedPrefix: identity,
        selectedText: identity,
        description: identity,
        scrollInfo: identity,
        noMatch: identity,
    },
};

export function makeEditor(): Editor {
    return new Editor(new StubTui(new NullTerminal()), theme);
}

export function makeVimEditor(): VimEditor {
    return new VimEditor(
        new StubTui(new NullTerminal()),
        theme,
        new KeybindingsManager(),
    );
}

/** Port plus the raw editor it drives, with the text loaded as a typed buffer. */
export function makePort(text: string): { editor: Editor; port: EditorPort } {
    const editor = makeEditor();
    const port = new EditorPort(editor, (d) => editor.handleInput(d));
    editor.insertTextAtCursor(text);
    return { editor, port };
}
