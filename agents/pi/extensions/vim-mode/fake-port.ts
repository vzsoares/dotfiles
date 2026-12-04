import { decodeKittyPrintable } from '@earendil-works/pi-tui';

import { VimController } from './controller.ts';
import { advance, clampNormal, nextCol, prevCol } from './text.ts';
import type { BufferPort, Pos } from './types.ts';

/** In-memory BufferPort that mimics the editor's typing, arrows and backspace. */
export class FakePort implements BufferPort {
    lines: string[];
    cursor: Pos = { line: 0, col: 0 };
    submitted = 0;
    private history: string[][] = [];

    constructor(text = '') {
        this.lines = text.split('\n');
        this.cursor = {
            line: this.lines.length - 1,
            col: (this.lines[this.lines.length - 1] ?? '').length,
        };
    }

    getLines(): string[] {
        return [...this.lines];
    }

    getCursor(): Pos {
        return { ...this.cursor };
    }

    moveTo(pos: Pos): void {
        this.cursor = { ...pos };
    }

    replaceRange(start: Pos, end: Pos, text: string): void {
        const head = (this.lines[start.line] ?? '').slice(0, start.col);
        const tail = (this.lines[end.line] ?? '').slice(end.col);
        const mid = text.split('\n');
        const merged = [...mid];
        merged[0] = head + (merged[0] ?? '');
        merged[merged.length - 1] = (merged[merged.length - 1] ?? '') + tail;
        this.lines.splice(start.line, end.line - start.line + 1, ...merged);
        this.cursor = advance(start, text);
    }

    beginChange(): void {
        this.history.push([...this.lines]);
    }

    endChange(): void {}

    undoChange(): void {
        const prev = this.history.pop();
        if (prev) this.lines = prev;
        this.cursor = clampNormal(this.lines, this.cursor);
    }

    resetHistory(): void {
        this.history = [];
    }

    autocomplete = false;

    isShowingAutocomplete(): boolean {
        return this.autocomplete;
    }

    passthrough(raw: string): void {
        const data = decodeKittyPrintable(raw) ?? raw;
        const { line, col } = this.cursor;
        const text = this.lines[line] ?? '';
        if (data === '\x1b[D') {
            if (col > 0) this.cursor = { line, col: prevCol(text, col) };
            else if (line > 0)
                this.cursor = {
                    line: line - 1,
                    col: (this.lines[line - 1] ?? '').length,
                };
        } else if (data === '\x1b[C') {
            if (col < text.length)
                this.cursor = { line, col: nextCol(text, col) };
            else if (line + 1 < this.lines.length)
                this.cursor = { line: line + 1, col: 0 };
        } else if (data === '\x1b[A' || data === '\x1b[B') {
            this.arrows.push(data);
            const to = Math.min(
                this.lines.length - 1,
                Math.max(0, line + (data === '\x1b[A' ? -1 : 1)),
            );
            this.cursor = {
                line: to,
                col: Math.min(col, (this.lines[to] ?? '').length),
            };
        } else if (data === '\x7f') {
            if (col > 0)
                this.replaceRange(
                    { line, col: prevCol(text, col) },
                    this.cursor,
                    '',
                );
            else if (line > 0)
                this.replaceRange(
                    {
                        line: line - 1,
                        col: (this.lines[line - 1] ?? '').length,
                    },
                    this.cursor,
                    '',
                );
        } else if (data === '\r') {
            this.submitted++;
            this.lines = [''];
            this.cursor = { line: 0, col: 0 };
        } else if (!data.startsWith('\x1b') && data >= ' ') {
            this.replaceRange(this.cursor, this.cursor, data);
        } else {
            this.passed.push(raw);
        }
    }

    passed: string[] = [];
    /** Up/Down presses the controller sent. */
    arrows: string[] = [];
}

export interface Harness {
    port: FakePort;
    vim: VimController;
    /** Types keys one by one; `<Esc>` and `<CR>` are named keys. */
    keys(seq: string): void;
    text(): string;
}

export function harness(
    text: string,
    cursor?: Pos,
    mode: 'normal' | 'insert' = 'normal',
): Harness {
    const port = new FakePort(text);
    if (cursor) port.cursor = cursor;
    const vim = new VimController(port);
    vim.mode = mode;
    return {
        port,
        vim,
        keys(seq) {
            const re = /<Esc>|<CR>|<C-\[>|[\s\S]/gu;
            for (const k of seq.match(re) ?? []) {
                vim.handleKey(
                    k === '<Esc>' || k === '<C-[>'
                        ? '\x1b'
                        : k === '<CR>'
                          ? '\r'
                          : k,
                );
            }
        },
        text: () => port.lines.join('\n'),
    };
}
