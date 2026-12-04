import {
    CustomEditor,
    type KeybindingsManager,
} from '@earendil-works/pi-coding-agent';
import type { EditorOptions, EditorTheme, TUI } from '@earendil-works/pi-tui';
import { truncateToWidth, visibleWidth } from '@earendil-works/pi-tui';

import { VimController } from './controller.ts';
import { EditorPort } from './editor-port.ts';

export class VimEditor extends CustomEditor {
    private readonly vim: VimController;

    constructor(
        tui: TUI,
        theme: EditorTheme,
        keybindings: KeybindingsManager,
        options?: EditorOptions,
    ) {
        super(tui, theme, keybindings, options);
        this.vim = new VimController(
            new EditorPort(this, (data) => super.handleInput(data)),
        );
    }

    get vimMode(): string {
        return this.vim.mode;
    }

    handleInput(data: string): void {
        this.vim.handleKey(data);
    }

    render(width: number): string[] {
        const lines = [...super.render(width)];
        const last = lines.length - 1;
        const label = this.vim.mode === 'normal' ? ' NORMAL ' : ' INSERT ';
        const line = lines[last];
        if (line !== undefined && visibleWidth(line) >= label.length) {
            lines[last] =
                truncateToWidth(line, width - label.length, '') + label;
        }
        return lines;
    }
}
