import { enclosingPair, runEnd, runStart } from './motions.ts';
import { afterChar, charClass, nextCol, nextPos, prevPos } from './text.ts';
import type { Pos, Range } from './types.ts';

const PAIRS: Record<string, [string, string]> = {
    '(': ['(', ')'],
    ')': ['(', ')'],
    b: ['(', ')'],
    '[': ['[', ']'],
    ']': ['[', ']'],
    '{': ['{', '}'],
    '}': ['{', '}'],
    B: ['{', '}'],
};

export const OBJECT_KEYS = new Set(['w', 'W', '"', "'", ...Object.keys(PAIRS)]);

function range(start: Pos, end: Pos): Range {
    return { start, end, linewise: false };
}

function selectWord(
    lines: readonly string[],
    cur: Pos,
    around: boolean,
    big: boolean,
): Range | undefined {
    const c = charClass(lines, cur, big);
    if (c === -1) return undefined;
    const start = runStart(lines, cur, big);
    const runLast = runEnd(lines, cur, big);
    const end = afterChar(lines, runLast);
    if (!around) return range(start, end);
    const next = nextPos(lines, runLast);
    const sameLine = (p: Pos | undefined): p is Pos =>
        p !== undefined && p.line === cur.line;
    if (c === 0) {
        // Blank run plus the word after it.
        if (!sameLine(next)) return range(start, end);
        return range(start, afterChar(lines, runEnd(lines, next, big)));
    }
    if (sameLine(next) && charClass(lines, next, big) === 0) {
        return range(start, afterChar(lines, runEnd(lines, next, big)));
    }
    const before = prevPos(lines, start);
    if (sameLine(before) && charClass(lines, before, big) === 0) {
        return range(runStart(lines, before, big), end);
    }
    return range(start, end);
}

function selectQuote(
    lines: readonly string[],
    cur: Pos,
    around: boolean,
    quote: string,
): Range | undefined {
    const line = lines[cur.line] ?? '';
    const marks: number[] = [];
    for (let i = 0; i < line.length; i++) {
        if (line.charAt(i) === '\\') i++;
        else if (line.charAt(i) === quote) marks.push(i);
    }
    for (let i = 0; i + 1 < marks.length; i += 2) {
        const open = marks[i] ?? 0;
        const close = marks[i + 1] ?? 0;
        if (cur.col < open || cur.col > close) continue;
        if (!around)
            return range(
                { line: cur.line, col: open + 1 },
                { line: cur.line, col: close },
            );
        let end = close + 1;
        let start = open;
        if (/\s/u.test(line.charAt(end))) {
            while (end < line.length && /\s/u.test(line.charAt(end))) end++;
        } else {
            while (start > 0 && /\s/u.test(line.charAt(start - 1))) start--;
        }
        return range(
            { line: cur.line, col: start },
            { line: cur.line, col: end },
        );
    }
    return undefined;
}

function selectPair(
    lines: readonly string[],
    cur: Pos,
    around: boolean,
    key: string,
): Range | undefined {
    const pair = PAIRS[key];
    if (!pair) return undefined;
    const found = enclosingPair(lines, cur, pair[0], pair[1]);
    if (!found) return undefined;
    if (around) return range(found.open, afterChar(lines, found.close));
    const text = lines[found.open.line] ?? '';
    return range(
        { line: found.open.line, col: nextCol(text, found.open.col) },
        found.close,
    );
}

/** `key` is the object prefix (`i` or `a`) followed by the object character. */
export function selectObject(
    lines: readonly string[],
    cur: Pos,
    key: string,
): Range | undefined {
    const around = key.charAt(0) === 'a';
    const obj = key.slice(1);
    if (obj === 'w' || obj === 'W')
        return selectWord(lines, cur, around, obj === 'W');
    if (obj === '"' || obj === "'") return selectQuote(lines, cur, around, obj);
    return selectPair(lines, cur, around, obj);
}
