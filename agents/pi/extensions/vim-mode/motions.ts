import {
    afterChar,
    charAt,
    charClass,
    firstNonBlank,
    graphemeStarts,
    lastCharCol,
    lastLine,
    nextCol,
    nextPos,
    prevCol,
    prevPos,
} from './text.ts';
import type { Find, Pos } from './types.ts';

export interface Motion {
    pos: Pos;
    inclusive: boolean;
    linewise: boolean;
    find?: Find;
}

export interface MotionContext {
    lastFind?: Find;
}

const BRACKETS: Record<string, string> = {
    '(': ')',
    '[': ']',
    '{': '}',
    ')': '(',
    ']': '[',
    '}': '{',
};
const OPENERS = '([{';

function endOfBuffer(lines: readonly string[]): Pos {
    const line = lastLine(lines);
    return { line, col: (lines[line] ?? '').length };
}

export function wordForward(
    lines: readonly string[],
    from: Pos,
    big: boolean,
): Pos {
    let cur = from;
    const c = charClass(lines, cur, big);
    if (c >= 1) {
        for (;;) {
            const n = nextPos(lines, cur);
            if (!n) return endOfBuffer(lines);
            const crossed = n.line !== cur.line;
            cur = n;
            if (crossed || charClass(lines, n, big) !== c) break;
        }
    } else if (c === -1) {
        const n = nextPos(lines, cur);
        if (!n) return endOfBuffer(lines);
        cur = n;
    }
    for (;;) {
        if (charClass(lines, cur, big) !== 0) return cur;
        const n = nextPos(lines, cur);
        if (!n) return endOfBuffer(lines);
        cur = n;
    }
}

export function wordEnd(
    lines: readonly string[],
    from: Pos,
    big: boolean,
): Pos | undefined {
    let cur = nextPos(lines, from);
    if (!cur) return undefined;
    while (charClass(lines, cur, big) <= 0) {
        const n = nextPos(lines, cur);
        if (!n) return cur;
        cur = n;
    }
    return runEnd(lines, cur, big);
}

/** Last character of the same-class run containing pos, on its line. */
export function runEnd(lines: readonly string[], pos: Pos, big: boolean): Pos {
    const c = charClass(lines, pos, big);
    let cur = pos;
    for (;;) {
        const n = nextPos(lines, cur);
        if (!n || n.line !== cur.line || charClass(lines, n, big) !== c)
            return cur;
        cur = n;
    }
}

export function runStart(
    lines: readonly string[],
    pos: Pos,
    big: boolean,
): Pos {
    const c = charClass(lines, pos, big);
    let cur = pos;
    for (;;) {
        const n = prevPos(lines, cur);
        if (!n || n.line !== cur.line || charClass(lines, n, big) !== c)
            return cur;
        cur = n;
    }
}

export function wordBack(
    lines: readonly string[],
    from: Pos,
    big: boolean,
): Pos | undefined {
    let cur = prevPos(lines, from);
    if (!cur) return undefined;
    while (charClass(lines, cur, big) === 0) {
        const n = prevPos(lines, cur);
        if (!n) return cur;
        cur = n;
    }
    if (charClass(lines, cur, big) === -1) return cur;
    return runStart(lines, cur, big);
}

function repeat(
    count: number,
    from: Pos,
    step: (p: Pos) => Pos | undefined,
): Pos | undefined {
    let cur = from;
    for (let i = 0; i < count; i++) {
        const n = step(cur);
        if (!n) return i === 0 ? undefined : cur;
        cur = n;
    }
    return cur;
}

function findIn(
    line: string,
    col: number,
    find: Find,
    count: number,
    repeating: boolean,
): number | undefined {
    const starts = graphemeStarts(line);
    const forward = find.kind === 'f' || find.kind === 't';
    const till = find.kind === 't' || find.kind === 'T';
    const matches = (s: number): boolean =>
        line.slice(s, nextCol(line, s)) === find.ch;
    // A repeated t/T must not stay put on an adjacent match.
    const skipAdjacent = till && repeating;
    let seen = 0;
    if (forward) {
        for (const s of starts) {
            if (s <= col) continue;
            if (skipAdjacent && s === nextCol(line, col)) continue;
            if (matches(s) && ++seen === count)
                return till ? prevCol(line, s) : s;
        }
    } else {
        for (let i = starts.length - 1; i >= 0; i--) {
            const s = starts[i] ?? 0;
            if (s >= col) continue;
            if (skipAdjacent && s === prevCol(line, col)) continue;
            if (matches(s) && ++seen === count)
                return till ? nextCol(line, s) : s;
        }
    }
    return undefined;
}

function reverse(find: Find): Find {
    const kind = { f: 'F', F: 'f', t: 'T', T: 't' } as const;
    return { kind: kind[find.kind], ch: find.ch };
}

function matchBracket(lines: readonly string[], from: Pos): Pos | undefined {
    let start: Pos | undefined;
    const text = lines[from.line] ?? '';
    for (let c = from.col; c < text.length; c = nextCol(text, c)) {
        if (BRACKETS[text.charAt(c)]) {
            start = { line: from.line, col: c };
            break;
        }
    }
    if (!start) return undefined;
    const open = charAt(lines, start);
    const partner = BRACKETS[open] ?? '';
    const forward = OPENERS.includes(open);
    let depth = 0;
    let cur: Pos | undefined = start;
    while (cur) {
        const ch = charAt(lines, cur);
        if (ch === open) depth++;
        else if (ch === partner && --depth === 0) return cur;
        cur = forward ? nextPos(lines, cur) : prevPos(lines, cur);
    }
    return undefined;
}

/** Matching open/close position for a bracket pair that encloses pos. */
export function enclosingPair(
    lines: readonly string[],
    pos: Pos,
    open: string,
    close: string,
): { open: Pos; close: Pos } | undefined {
    const here = charAt(lines, pos);
    let openPos: Pos | undefined;
    if (here === open) {
        openPos = pos;
    } else {
        let depth = 0;
        let cur = prevPos(lines, pos);
        while (cur) {
            const ch = charAt(lines, cur);
            if (ch === close) depth++;
            else if (ch === open && depth-- === 0) {
                openPos = cur;
                break;
            }
            cur = prevPos(lines, cur);
        }
    }
    if (!openPos) return undefined;
    let depth = 1;
    let cur = nextPos(lines, openPos);
    while (cur) {
        const ch = charAt(lines, cur);
        if (ch === open) depth++;
        else if (ch === close && --depth === 0)
            return { open: openPos, close: cur };
        cur = nextPos(lines, cur);
    }
    return undefined;
}

/** Resolves one motion key (`w`, `gg`, `fx`, ...). Returns undefined when it cannot move. */
export function motion(
    lines: readonly string[],
    cur: Pos,
    key: string,
    count: number | undefined,
    ctx: MotionContext,
    forChange = false,
): Motion | undefined {
    const n = count ?? 1;
    const text = lines[cur.line] ?? '';
    const move = (
        pos: Pos | undefined,
        inclusive = false,
    ): Motion | undefined =>
        pos ? { pos, inclusive, linewise: false } : undefined;
    const lineMove = (line: number): Motion => ({
        pos: { line, col: firstNonBlank(lines[line] ?? '') },
        inclusive: false,
        linewise: true,
    });
    switch (key) {
        case 'h': {
            if (cur.col === 0) return undefined;
            let col = cur.col;
            for (let i = 0; i < n && col > 0; i++) col = prevCol(text, col);
            return move({ line: cur.line, col });
        }
        case 'l':
        case ' ': {
            if (cur.col >= text.length) return undefined;
            let col = cur.col;
            for (let i = 0; i < n && col < text.length; i++)
                col = nextCol(text, col);
            return move({ line: cur.line, col });
        }
        case 'j':
        case 'k': {
            const target =
                key === 'j'
                    ? Math.min(lastLine(lines), cur.line + n)
                    : Math.max(0, cur.line - n);
            if (target === cur.line) return undefined;
            return {
                pos: { line: target, col: cur.col },
                inclusive: false,
                linewise: true,
            };
        }
        case 'w':
        case 'W': {
            const big = key === 'W';
            if (forChange && charClass(lines, cur, big) >= 1) {
                let pos: Pos | undefined = runEnd(lines, cur, big);
                for (let i = 1; i < n && pos; i++)
                    pos = wordEnd(lines, pos, big) ?? pos;
                return move(pos, true);
            }
            let pos = cur;
            for (let i = 0; i < n; i++) pos = wordForward(lines, pos, big);
            return move(pos);
        }
        case 'e':
        case 'E':
            return move(
                repeat(n, cur, (p) => wordEnd(lines, p, key === 'E')),
                true,
            );
        case 'b':
        case 'B':
            return move(repeat(n, cur, (p) => wordBack(lines, p, key === 'B')));
        case '0':
            return move({ line: cur.line, col: 0 });
        case '^':
            return move({ line: cur.line, col: firstNonBlank(text) });
        case '$': {
            const line = Math.min(lastLine(lines), cur.line + n - 1);
            return move({ line, col: lastCharCol(lines[line] ?? '') }, true);
        }
        case 'gg':
            return lineMove(
                Math.min(lastLine(lines), Math.max(0, (count ?? 1) - 1)),
            );
        case 'G':
            return lineMove(
                count === undefined
                    ? lastLine(lines)
                    : Math.min(lastLine(lines), count - 1),
            );
        case '%': {
            const pos = matchBracket(lines, cur);
            return move(pos, true);
        }
        case ';':
        case ',': {
            if (!ctx.lastFind) return undefined;
            const find = key === ';' ? ctx.lastFind : reverse(ctx.lastFind);
            const col = findIn(text, cur.col, find, n, true);
            if (col === undefined) return undefined;
            return {
                pos: { line: cur.line, col },
                inclusive: find.kind === 'f' || find.kind === 't',
                linewise: false,
            };
        }
        default: {
            const kind = key.charAt(0);
            const ch = key.slice(1);
            if (
                (kind === 'f' ||
                    kind === 'F' ||
                    kind === 't' ||
                    kind === 'T') &&
                ch
            ) {
                const find: Find = { kind, ch };
                const col = findIn(text, cur.col, find, n, false);
                if (col === undefined) return undefined;
                return {
                    pos: { line: cur.line, col },
                    inclusive: kind === 'f' || kind === 't',
                    linewise: false,
                    find,
                };
            }
            return undefined;
        }
    }
}

/** Exclusive end of an inclusive motion target. */
export function inclusiveEnd(lines: readonly string[], pos: Pos): Pos {
    return afterChar(lines, pos);
}
