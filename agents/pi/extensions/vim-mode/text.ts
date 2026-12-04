import type { Pos } from './types.ts';

const segmenter = new Intl.Segmenter(undefined, { granularity: 'grapheme' });
const cache = new Map<string, number[]>();

/** Start column of every grapheme in the line. */
export function graphemeStarts(line: string): number[] {
    const hit = cache.get(line);
    if (hit) return hit;
    const starts: number[] = [];
    for (const s of segmenter.segment(line)) starts.push(s.index);
    if (cache.size > 512) cache.clear();
    cache.set(line, starts);
    return starts;
}

/** Column just after the grapheme starting at (or containing) col. */
export function nextCol(line: string, col: number): number {
    for (const s of graphemeStarts(line)) {
        if (s > col) return s;
    }
    return line.length;
}

/** Start column of the grapheme before col; 0 at the line start. */
export function prevCol(line: string, col: number): number {
    let prev = 0;
    for (const s of graphemeStarts(line)) {
        if (s >= col) break;
        prev = s;
    }
    return prev;
}

export function lastCharCol(line: string): number {
    const starts = graphemeStarts(line);
    return starts[starts.length - 1] ?? 0;
}

/** Start of the grapheme containing col. */
export function snapCol(line: string, col: number): number {
    let at = 0;
    for (const s of graphemeStarts(line)) {
        if (s > col) break;
        at = s;
    }
    return at;
}

export function cmpPos(a: Pos, b: Pos): number {
    return a.line - b.line || a.col - b.col;
}

export function samePos(a: Pos, b: Pos): boolean {
    return a.line === b.line && a.col === b.col;
}

/** Column of the first non-blank, or the line length when blank. */
export function leadingBlanks(line: string): number {
    return line.length - line.trimStart().length;
}

export function firstNonBlank(line: string): number {
    const col = leadingBlanks(line);
    return col >= line.length ? lastCharCol(line) : col;
}

export function lastLine(lines: readonly string[]): number {
    return Math.max(0, lines.length - 1);
}

/** Puts a normal-mode cursor on a character: inside the buffer and on a grapheme start. */
export function clampNormal(lines: readonly string[], pos: Pos): Pos {
    const line = Math.min(Math.max(0, pos.line), lastLine(lines));
    const text = lines[line] ?? '';
    if (text.length === 0) return { line, col: 0 };
    return {
        line,
        col: Math.min(snapCol(text, Math.max(0, pos.col)), lastCharCol(text)),
    };
}

export function charAt(lines: readonly string[], pos: Pos): string {
    const text = lines[pos.line] ?? '';
    return text.slice(pos.col, nextCol(text, pos.col));
}

/** Next character position across lines; an empty line is one stop. */
export function nextPos(lines: readonly string[], pos: Pos): Pos | undefined {
    const text = lines[pos.line] ?? '';
    const col = nextCol(text, pos.col);
    if (col < text.length) return { line: pos.line, col };
    if (pos.line + 1 < lines.length) return { line: pos.line + 1, col: 0 };
    return undefined;
}

export function prevPos(lines: readonly string[], pos: Pos): Pos | undefined {
    if (pos.col > 0) {
        return { line: pos.line, col: prevCol(lines[pos.line] ?? '', pos.col) };
    }
    if (pos.line > 0) {
        return {
            line: pos.line - 1,
            col: lastCharCol(lines[pos.line - 1] ?? ''),
        };
    }
    return undefined;
}

/** Position after the character at pos, clamped to the line end. */
export function afterChar(lines: readonly string[], pos: Pos): Pos {
    const text = lines[pos.line] ?? '';
    return {
        line: pos.line,
        col: Math.min(nextCol(text, pos.col), text.length),
    };
}

/** Position reached by inserting text at pos. */
export function advance(pos: Pos, text: string): Pos {
    const parts = text.split('\n');
    if (parts.length === 1)
        return { line: pos.line, col: pos.col + text.length };
    return {
        line: pos.line + parts.length - 1,
        col: (parts[parts.length - 1] ?? '').length,
    };
}

export function rangeText(
    lines: readonly string[],
    start: Pos,
    end: Pos,
): string {
    if (start.line === end.line) {
        return (lines[start.line] ?? '').slice(start.col, end.col);
    }
    const out = [(lines[start.line] ?? '').slice(start.col)];
    for (let l = start.line + 1; l < end.line; l++) out.push(lines[l] ?? '');
    out.push((lines[end.line] ?? '').slice(0, end.col));
    return out.join('\n');
}

/** 0 blank, 1 word, 2 punctuation, -1 empty line. */
export function charClass(
    lines: readonly string[],
    pos: Pos,
    big: boolean,
): number {
    const text = lines[pos.line] ?? '';
    if (text.length === 0) return -1;
    const ch = charAt(lines, pos);
    if (/^\s*$/u.test(ch)) return 0;
    if (big) return 1;
    return /^[\p{L}\p{N}_]/u.test(ch) ? 1 : 2;
}
