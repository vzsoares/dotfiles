export interface Pos {
    line: number;
    col: number;
}

/** Charwise ranges end exclusive; linewise ranges cover whole lines start.line..end.line. */
export interface Range {
    start: Pos;
    end: Pos;
    linewise: boolean;
}

export interface Register {
    text: string;
    linewise: boolean;
}

export interface Edit {
    start: Pos;
    end: Pos;
    text: string;
}

export interface Find {
    kind: 'f' | 'F' | 't' | 'T';
    ch: string;
}

export interface BufferPort {
    getLines(): string[];
    getCursor(): Pos;
    moveTo(pos: Pos): void;
    replaceRange(start: Pos, end: Pos, text: string): void;
    /** Opens an undo unit: everything until endChange is undone by one undoChange. */
    beginChange(): void;
    endChange(): void;
    undoChange(): void;
    resetHistory(): void;
    passthrough(data: string): void;
    isShowingAutocomplete(): boolean;
}
