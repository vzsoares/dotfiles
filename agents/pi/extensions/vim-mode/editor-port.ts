import { cmpPos, samePos } from './text.ts';
import type { BufferPort, Pos } from './types.ts';

const LEFT = '\x1b[D';
const RIGHT = '\x1b[C';
const BACKSPACE = '\x7f';
const UNDO = '\x1f';

/** The slice of pi-tui's Editor public API the adapter uses. */
export interface EditorLike {
    getText(): string;
    getLines(): string[];
    getCursor(): Pos;
    insertTextAtCursor(text: string): void;
    isShowingAutocomplete(): boolean;
}

interface Change {
    before: string;
    presses: number;
}

/**
 * BufferPort over the public Editor API only. Editor state is private, and
 * setText() would drop paste markers and jump the cursor, so every edit is
 * arrow/backspace key presses plus insertTextAtCursor.
 */
export class EditorPort implements BufferPort {
    private changes: Change[] = [];
    private open: Change | undefined;

    constructor(
        private readonly editor: EditorLike,
        /** Feeds keys to the base editor, bypassing the vim layer. */
        private readonly send: (data: string) => void,
    ) {}

    getLines(): string[] {
        return this.editor.getLines();
    }

    getCursor(): Pos {
        return this.editor.getCursor();
    }

    /** Arrow presses until the cursor reaches target; stops when it passes (mid-grapheme) or stalls. */
    moveTo(target: Pos): void {
        const cap = this.editor.getText().length * 2 + 16;
        for (let i = 0; i < cap; i++) {
            const cur = this.editor.getCursor();
            const dir = cmpPos(cur, target);
            if (dir === 0) return;
            this.send(dir < 0 ? RIGHT : LEFT);
            const next = this.editor.getCursor();
            if (samePos(cur, next)) return;
            const side = cmpPos(next, target);
            if (side === 0 || (dir < 0 ? side > 0 : side < 0)) return;
        }
    }

    replaceRange(start: Pos, end: Pos, text: string): void {
        this.moveTo(end);
        // Moving left over a paste marker lands before it; step right so it lies inside the range.
        if (cmpPos(this.editor.getCursor(), end) < 0) this.moveTo(end);
        const cap = this.editor.getText().length + 16;
        for (let i = 0; i < cap; i++) {
            const cur = this.editor.getCursor();
            if (cmpPos(cur, start) <= 0) break;
            this.send(BACKSPACE);
            this.count();
            if (samePos(cur, this.editor.getCursor())) break;
        }
        if (text !== '') {
            this.editor.insertTextAtCursor(text);
            this.count();
        }
    }

    beginChange(): void {
        this.open = { before: this.editor.getText(), presses: 0 };
        this.changes.push(this.open);
    }

    endChange(): void {
        this.open = undefined;
    }

    /** Presses editor undo until the text matches the state before the last change. */
    undoChange(): void {
        this.open = undefined;
        for (let c = this.changes.pop(); c; c = this.changes.pop()) {
            if (this.editor.getText() === c.before) continue;
            for (
                let i = 0;
                i <= c.presses && this.editor.getText() !== c.before;
                i++
            )
                this.send(UNDO);
            return;
        }
    }

    resetHistory(): void {
        this.changes = [];
        this.open = undefined;
    }

    isShowingAutocomplete(): boolean {
        return this.editor.isShowingAutocomplete();
    }

    passthrough(data: string): void {
        this.count();
        this.send(data);
    }

    private count(): void {
        if (this.open) this.open.presses++;
    }
}
