import type { Motion } from './motions.ts';
import {
    advance,
    afterChar,
    clampNormal,
    cmpPos,
    firstNonBlank,
    graphemeStarts,
    lastLine,
    nextCol,
    prevCol,
    rangeText,
} from './text.ts';
import type { Edit, Pos, Range, Register } from './types.ts';

export interface Plan {
    edits: Edit[];
    register?: Register;
    /** Cursor in post-edit coordinates. */
    cursor: Pos;
    insert?: boolean;
}

export const INDENT = '  ';

/** Turns a motion from `cur` into the range an operator acts on. */
export function motionRange(
    lines: readonly string[],
    cur: Pos,
    m: Motion,
): Range | undefined {
    if (m.linewise) {
        const a = Math.min(cur.line, m.pos.line);
        const b = Math.max(cur.line, m.pos.line);
        return {
            start: { line: a, col: 0 },
            end: { line: b, col: (lines[b] ?? '').length },
            linewise: true,
        };
    }
    const forward =
        m.pos.line > cur.line ||
        (m.pos.line === cur.line && m.pos.col >= cur.col);
    const start = forward ? cur : m.pos;
    let end = forward ? m.pos : cur;
    if (m.inclusive) end = afterChar(lines, end);
    // An exclusive end in column 0 stops at the previous line end.
    if (!m.inclusive && end.col === 0 && end.line > start.line) {
        end = { line: end.line - 1, col: (lines[end.line - 1] ?? '').length };
    }
    return { start, end, linewise: false };
}

/** Visual selection, both ends inclusive; stale ends are clamped into the buffer. */
export function selectionRange(
    lines: readonly string[],
    anchor: Pos,
    cursor: Pos,
    linewise: boolean,
): Range {
    const a = clampNormal(lines, anchor);
    const b = clampNormal(lines, cursor);
    const [first, last] = cmpPos(a, b) <= 0 ? [a, b] : [b, a];
    if (linewise) {
        return {
            start: { line: first.line, col: 0 },
            end: { line: last.line, col: (lines[last.line] ?? '').length },
            linewise: true,
        };
    }
    return { start: first, end: afterChar(lines, last), linewise: false };
}

/** Size shown in the mode label: `12c` (a line break counts 1) or `3L`. */
export function selectionSize(
    lines: readonly string[],
    anchor: Pos,
    cursor: Pos,
    linewise: boolean,
): string {
    const { start, end } = selectionRange(lines, anchor, cursor, linewise);
    if (linewise) return `${end.line - start.line + 1}L`;
    return `${graphemeStarts(rangeText(lines, start, end)).length}c`;
}

export function lineRange(
    lines: readonly string[],
    cur: Pos,
    count: number,
): Range {
    const b = Math.min(lastLine(lines), cur.line + count - 1);
    return {
        start: { line: cur.line, col: 0 },
        end: { line: b, col: (lines[b] ?? '').length },
        linewise: true,
    };
}

export function planOperator(
    op: 'd' | 'c' | 'y',
    lines: readonly string[],
    range: Range,
    cur: Pos,
): Plan {
    const { start, end } = range;
    if (!range.linewise) {
        const register = {
            text: rangeText(lines, start, end),
            linewise: false,
        };
        if (op === 'y') return { edits: [], register, cursor: start };
        return {
            edits: [{ start, end, text: '' }],
            register,
            cursor: start,
            insert: op === 'c',
        };
    }
    const a = start.line;
    const b = end.line;
    const register = {
        text: rangeText(lines, { line: a, col: 0 }, end),
        linewise: true,
    };
    if (op === 'y') {
        return {
            edits: [],
            register,
            cursor: { line: a, col: cur.line === a ? cur.col : 0 },
        };
    }
    if (op === 'c') {
        return {
            edits: [{ start: { line: a, col: 0 }, end, text: '' }],
            register,
            cursor: { line: a, col: 0 },
            insert: true,
        };
    }
    if (b < lastLine(lines)) {
        const next = lines[b + 1] ?? '';
        return {
            edits: [
                {
                    start: { line: a, col: 0 },
                    end: { line: b + 1, col: 0 },
                    text: '',
                },
            ],
            register,
            cursor: { line: a, col: firstNonBlank(next) },
        };
    }
    if (a > 0) {
        const prev = lines[a - 1] ?? '';
        return {
            edits: [
                { start: { line: a - 1, col: prev.length }, end, text: '' },
            ],
            register,
            cursor: { line: a - 1, col: firstNonBlank(prev) },
        };
    }
    return {
        edits: [{ start: { line: 0, col: 0 }, end, text: '' }],
        register,
        cursor: { line: 0, col: 0 },
    };
}

export function planIndent(
    op: '>' | '<',
    lines: readonly string[],
    range: Range,
): Plan {
    const edits: Edit[] = [];
    const a = range.start.line;
    for (let l = a; l <= range.end.line; l++) {
        const text = lines[l] ?? '';
        if (op === '>') {
            if (text.length > 0)
                edits.push({
                    start: { line: l, col: 0 },
                    end: { line: l, col: 0 },
                    text: INDENT,
                });
        } else {
            const strip = /^ {1,2}/u.exec(text)?.[0].length ?? 0;
            if (strip > 0)
                edits.push({
                    start: { line: l, col: 0 },
                    end: { line: l, col: strip },
                    text: '',
                });
        }
    }
    const first = lines[a] ?? '';
    const shifted =
        op === '>'
            ? first.length > 0
                ? INDENT + first
                : first
            : first.replace(/^ {1,2}/u, '');
    return { edits, cursor: { line: a, col: firstNonBlank(shifted) } };
}

export function planPaste(
    lines: readonly string[],
    cur: Pos,
    reg: Register,
    before: boolean,
    count: number,
): Plan | undefined {
    if (reg.text === '' && !reg.linewise) return undefined;
    const line = lines[cur.line] ?? '';
    if (reg.linewise) {
        const block = Array(count).fill(reg.text).join('\n');
        const col = firstNonBlank(reg.text.split('\n')[0] ?? '');
        if (before) {
            const at = { line: cur.line, col: 0 };
            return {
                edits: [{ start: at, end: at, text: `${block}\n` }],
                cursor: { line: cur.line, col },
            };
        }
        const at = { line: cur.line, col: line.length };
        return {
            edits: [{ start: at, end: at, text: `\n${block}` }],
            cursor: { line: cur.line + 1, col },
        };
    }
    const at =
        before || line.length === 0
            ? { line: cur.line, col: before ? cur.col : 0 }
            : { line: cur.line, col: nextCol(line, cur.col) };
    const text = reg.text.repeat(count);
    const edit = { start: at, end: at, text };
    if (text.includes('\n')) return { edits: [edit], cursor: at };
    const last = advance(at, text);
    return {
        edits: [edit],
        cursor: {
            line: last.line,
            col: prevCol(
                (lines[at.line] ?? '').slice(0, at.col) + text,
                last.col,
            ),
        },
    };
}

export function planJoin(
    lines: readonly string[],
    line: number,
    count: number,
): Plan | undefined {
    const n = Math.max(2, count);
    if (line >= lastLine(lines)) return undefined;
    const edits: Edit[] = [];
    let cur = lines[line] ?? '';
    let cursorCol = 0;
    for (let i = 1; i < n && line + i < lines.length; i++) {
        const next = lines[line + i] ?? '';
        const trimmed = next.trimStart();
        const sep = trimmed === '' || cur === '' || /\s$/u.test(cur) ? '' : ' ';
        edits.push({
            start: { line, col: cur.length },
            end: { line: line + 1, col: next.length - trimmed.length },
            text: sep,
        });
        cursorCol = cur.length;
        cur = cur + sep + trimmed;
    }
    return { edits, cursor: { line, col: cursorCol } };
}

export function planReplace(
    lines: readonly string[],
    cur: Pos,
    ch: string,
    count: number,
): Plan | undefined {
    const text = lines[cur.line] ?? '';
    const starts = graphemeStarts(text).filter((s) => s >= cur.col);
    if (starts.length < count) return undefined;
    const end = starts[count] ?? text.length;
    return {
        edits: [
            {
                start: cur,
                end: { line: cur.line, col: end },
                text: ch.repeat(count),
            },
        ],
        cursor: { line: cur.line, col: cur.col + ch.length * (count - 1) },
    };
}

export function planOpenLine(
    lines: readonly string[],
    cur: Pos,
    above: boolean,
): Plan {
    const text = lines[cur.line] ?? '';
    const at = { line: cur.line, col: above ? 0 : text.length };
    return {
        edits: [{ start: at, end: at, text: '\n' }],
        cursor: { line: above ? cur.line : cur.line + 1, col: 0 },
        insert: true,
    };
}
