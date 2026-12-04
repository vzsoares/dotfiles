import { decodeKittyPrintable, matchesKey } from '@earendil-works/pi-tui';

import { type Motion, motion } from './motions.ts';
import {
    lineRange,
    motionRange,
    type Plan,
    planIndent,
    planJoin,
    planOpenLine,
    planOperator,
    planPaste,
    planReplace,
    selectionRange,
    selectionSize,
} from './operators.ts';
import { type Cmd, parse, parseVisual } from './parser.ts';
import {
    clampNormal,
    cmpPos,
    graphemeStarts,
    leadingBlanks,
    nextCol,
    samePos,
} from './text.ts';
import { selectObject } from './textobjects.ts';
import type { BufferPort, Find, Pos, Range, Register } from './types.ts';

export type Mode = 'normal' | 'insert' | 'visual' | 'vline';

const LEFT = '\x1b[D';
const UP = '\x1b[A';
const DOWN = '\x1b[B';

const VISUAL_OPS: Record<string, { op: 'd' | 'c' | 'y'; lines: boolean }> = {
    d: { op: 'd', lines: false },
    x: { op: 'd', lines: false },
    X: { op: 'd', lines: true },
    D: { op: 'd', lines: true },
    c: { op: 'c', lines: false },
    s: { op: 'c', lines: false },
    S: { op: 'c', lines: true },
    C: { op: 'c', lines: true },
    y: { op: 'y', lines: false },
    Y: { op: 'y', lines: true },
};

/** Simple commands that are shorthand for an operator plus motion. */
const SHORTHAND: Record<string, Pick<Cmd, 'op' | 'kind' | 'key'>> = {
    x: { op: 'd', kind: 'motion', key: 'l' },
    X: { op: 'd', kind: 'motion', key: 'h' },
    D: { op: 'd', kind: 'motion', key: '$' },
    C: { op: 'c', kind: 'motion', key: '$' },
    s: { op: 'c', kind: 'motion', key: 'l' },
    S: { op: 'c', kind: 'line', key: 'c' },
    Y: { op: 'y', kind: 'line', key: 'y' },
};

interface DotRecord {
    keys: string[];
    insert: string[];
}

function isEscape(data: string): boolean {
    return data === '\x1b' || matchesKey(data, 'escape');
}

/** Kitty keyboard protocol sends printable keys as CSI-u, so decode before taking raw bytes. */
function printable(data: string): string | undefined {
    const kitty = decodeKittyPrintable(data);
    if (kitty !== undefined) return kitty;
    if (
        data.length === 0 ||
        [...data].some((c) => (c.codePointAt(0) ?? 0) < 32 || c === '\x7f')
    )
        return undefined;
    return graphemeStarts(data).length === 1 ? data : undefined;
}

/** `dw` on a line's last word stops at the line end instead of joining the next line. */
function wordStop(lines: string[], cur: Pos, key: string, m: Motion): Motion {
    if ((key !== 'w' && key !== 'W') || m.pos.line <= cur.line) return m;
    const text = lines[m.pos.line] ?? '';
    if (text.slice(0, m.pos.col).trim() !== '') return m;
    const line = m.pos.line - 1;
    return { ...m, pos: { line, col: (lines[line] ?? '').length } };
}

export class VimController {
    mode: Mode = 'insert';
    private pending: string[] = [];
    private register: Register | undefined;
    private lastFind: Find | undefined;
    private dot: DotRecord | undefined;
    private insertLog: string[] = [];
    private replaying = false;
    private anchor: Pos | undefined;

    constructor(private readonly port: BufferPort) {}

    /** Text for the bottom-border mode label. */
    get label(): string {
        if (this.mode !== 'visual' && this.mode !== 'vline')
            return this.mode === 'normal' ? 'NORMAL' : 'INSERT';
        const linewise = this.mode === 'vline';
        const cursor = this.port.getCursor();
        const size = selectionSize(
            this.port.getLines(),
            this.anchor ?? cursor,
            cursor,
            linewise,
        );
        return `${linewise ? 'V-LINE' : 'VISUAL'} ${size}`;
    }

    /** Back to INSERT with no pending command or undo history (submit, new session). */
    reset(): void {
        this.mode = 'insert';
        this.anchor = undefined;
        this.pending = [];
        this.port.endChange();
        this.port.resetHistory();
    }

    handleKey(data: string): void {
        if (this.mode === 'insert') this.insertKey(data);
        else if (this.mode === 'normal') this.normalKey(data);
        else this.visualKey(data);
    }

    private insertKey(data: string): void {
        if (isEscape(data)) {
            if (this.port.isShowingAutocomplete()) this.port.passthrough(data);
            else this.leaveInsert();
            return;
        }
        if (!this.replaying) this.insertLog.push(data);
        this.port.passthrough(data);
        if (matchesKey(data, 'enter')) {
            const lines = this.port.getLines();
            if (lines.length === 1 && lines[0] === '') this.port.resetHistory();
        }
    }

    private leaveInsert(): void {
        this.mode = 'normal';
        this.port.endChange();
        if (this.port.getCursor().col > 0) this.port.passthrough(LEFT);
    }

    private normalKey(data: string): void {
        if (isEscape(data)) {
            if (this.pending.length > 0) this.pending = [];
            else this.port.passthrough(data);
            return;
        }
        const ch = printable(data);
        if (ch === undefined) {
            this.pending = [];
            this.port.passthrough(data);
            if (matchesKey(data, 'enter')) this.reset();
            return;
        }
        this.feed(ch);
    }

    private visualKey(data: string): void {
        if (isEscape(data)) {
            if (this.pending.length > 0) this.pending = [];
            else this.exitVisual();
            return;
        }
        const ch = printable(data);
        if (ch !== undefined) {
            this.feedVisual(ch);
            return;
        }
        const arrow = matchesKey(data, 'left')
            ? 'h'
            : matchesKey(data, 'right')
              ? 'l'
              : matchesKey(data, 'up')
                ? 'k'
                : matchesKey(data, 'down')
                  ? 'j'
                  : undefined;
        if (arrow !== undefined) {
            this.feedVisual(arrow);
            return;
        }
        this.exitVisual();
        this.pending = [];
        this.port.passthrough(data);
        if (matchesKey(data, 'enter')) this.reset();
    }

    private exitVisual(): void {
        this.mode = 'normal';
        this.anchor = undefined;
    }

    private feedVisual(ch: string): void {
        this.pending.push(ch);
        const parsed = parseVisual(this.pending);
        if (parsed.status === 'need') return;
        this.pending = [];
        if (parsed.status !== 'ok') return;
        const lines = this.port.getLines();
        const cur = clampNormal(lines, this.port.getCursor());
        if (parsed.cmd.kind === 'simple')
            this.visualCommand(parsed.cmd.key, lines, cur);
        else this.visualMove(parsed.cmd, lines, cur);
    }

    private visualMove(cmd: Cmd, lines: string[], cur: Pos): void {
        if (cmd.key === 'j' || cmd.key === 'k') {
            // Up/Down past the first/last line would browse prompt history.
            const last = lines.length - 1;
            for (let i = 0; i < (cmd.count ?? 1); i++) {
                const line = this.port.getCursor().line;
                if (cmd.key === 'j' ? line >= last : line <= 0) break;
                this.port.passthrough(cmd.key === 'j' ? DOWN : UP);
            }
            this.port.moveTo(
                clampNormal(this.port.getLines(), this.port.getCursor()),
            );
            return;
        }
        this.move(cmd, lines, cur);
    }

    private visualCommand(key: string, lines: string[], cur: Pos): void {
        const anchor = this.anchor ?? cur;
        switch (key) {
            case 'v':
            case 'V': {
                const mode = key === 'v' ? 'visual' : 'vline';
                if (this.mode === mode) this.exitVisual();
                else this.mode = mode;
                return;
            }
            case 'o':
                this.anchor = cur;
                this.port.moveTo(clampNormal(lines, anchor));
                return;
        }
        const linewise = this.mode === 'vline';
        if (key === '>' || key === '<') {
            const range = selectionRange(lines, anchor, cur, true);
            this.exitVisual();
            this.apply(planIndent(key, lines, range), [], true, false);
            return;
        }
        const spec = VISUAL_OPS[key];
        if (!spec) return;
        const range = selectionRange(
            lines,
            anchor,
            cur,
            linewise || spec.lines,
        );
        const earlier = cmpPos(anchor, cur) <= 0 ? anchor : cur;
        this.exitVisual();
        if (
            spec.op === 'd' &&
            !range.linewise &&
            samePos(range.start, range.end)
        )
            return;
        this.apply(
            planOperator(spec.op, lines, range, clampNormal(lines, earlier)),
            [],
            spec.op !== 'y',
            false,
        );
    }

    private feed(ch: string): void {
        this.pending.push(ch);
        const parsed = parse(this.pending);
        if (parsed.status === 'need') return;
        const keys = this.pending;
        this.pending = [];
        if (parsed.status === 'ok') this.exec(parsed.cmd, keys);
    }

    private exec(cmd: Cmd, keys: string[]): void {
        const lines = this.port.getLines();
        const cur = clampNormal(lines, this.port.getCursor());
        if (cmd.kind === 'simple') this.simple(cmd, keys, lines, cur);
        else if (cmd.op) this.operate(cmd, cmd.op, keys, lines, cur);
        else this.move(cmd, lines, cur);
    }

    private move(cmd: Cmd, lines: string[], cur: Pos): void {
        if (cmd.key === 'j' || cmd.key === 'k') {
            for (let i = 0; i < (cmd.count ?? 1); i++)
                this.port.passthrough(cmd.key === 'j' ? DOWN : UP);
            return;
        }
        const m = motion(lines, cur, cmd.key, cmd.count, {
            lastFind: this.lastFind,
        });
        if (!m) return;
        if (m.find) this.lastFind = m.find;
        this.port.moveTo(clampNormal(lines, m.pos));
    }

    private operate(
        cmd: Cmd,
        op: NonNullable<Cmd['op']>,
        keys: string[],
        lines: string[],
        cur: Pos,
    ): void {
        let range: Range | undefined;
        if (cmd.kind === 'line') {
            range = lineRange(lines, cur, cmd.count ?? 1);
        } else if (cmd.kind === 'object') {
            range = selectObject(lines, cur, cmd.key);
        } else {
            const m = motion(
                lines,
                cur,
                cmd.key,
                cmd.count,
                { lastFind: this.lastFind },
                op === 'c',
            );
            if (m?.find) this.lastFind = m.find;
            if (m)
                range = motionRange(
                    lines,
                    cur,
                    wordStop(lines, cur, cmd.key, m),
                );
            else if (op === 'c' && (lines[cur.line] ?? '') === '')
                range = { start: cur, end: cur, linewise: false };
        }
        if (!range) return;
        if (op === '>' || op === '<') {
            this.apply(planIndent(op, lines, range), keys, true);
            return;
        }
        if (op === 'd' && !range.linewise && samePos(range.start, range.end))
            return;
        this.apply(planOperator(op, lines, range, cur), keys, op !== 'y');
    }

    private simple(cmd: Cmd, keys: string[], lines: string[], cur: Pos): void {
        const key = cmd.key;
        const n = cmd.count ?? 1;
        if (key === 'v' || key === 'V') {
            this.anchor = cur;
            this.mode = key === 'v' ? 'visual' : 'vline';
            return;
        }
        const line = lines[cur.line] ?? '';
        const shorthand = SHORTHAND[key];
        if (shorthand) {
            this.operate(
                { ...cmd, ...shorthand },
                shorthand.op ?? 'd',
                keys,
                lines,
                cur,
            );
            return;
        }
        switch (key) {
            case 'u':
                this.port.undoChange();
                this.port.moveTo(
                    clampNormal(this.port.getLines(), this.port.getCursor()),
                );
                return;
            case '.':
                this.repeatLast();
                return;
            case 'i':
                this.apply(
                    { edits: [], cursor: cur, insert: true },
                    keys,
                    true,
                );
                return;
            case 'a':
                this.apply(
                    {
                        edits: [],
                        cursor: { line: cur.line, col: nextCol(line, cur.col) },
                        insert: true,
                    },
                    keys,
                    true,
                );
                return;
            case 'I':
                this.apply(
                    {
                        edits: [],
                        cursor: { line: cur.line, col: leadingBlanks(line) },
                        insert: true,
                    },
                    keys,
                    true,
                );
                return;
            case 'A':
                this.apply(
                    {
                        edits: [],
                        cursor: { line: cur.line, col: line.length },
                        insert: true,
                    },
                    keys,
                    true,
                );
                return;
            case 'o':
            case 'O':
                this.apply(planOpenLine(lines, cur, key === 'O'), keys, true);
                return;
            case 'p':
            case 'P': {
                const plan =
                    this.register &&
                    planPaste(lines, cur, this.register, key === 'P', n);
                if (plan) this.apply(plan, keys, true);
                return;
            }
            case 'J': {
                const plan = planJoin(lines, cur.line, n);
                if (plan) this.apply(plan, keys, true);
                return;
            }
            default:
                if (key.startsWith('r')) {
                    const plan = planReplace(lines, cur, key.slice(1), n);
                    if (plan) this.apply(plan, keys, true);
                }
        }
    }

    private apply(
        plan: Plan,
        keys: string[],
        isChange: boolean,
        recordDot = true,
    ): void {
        const record = recordDot && !this.replaying;
        if (isChange) this.port.beginChange();
        for (const e of plan.edits) {
            if (!samePos(e.start, e.end) || e.text !== '')
                this.port.replaceRange(e.start, e.end, e.text);
        }
        if (plan.register) this.register = plan.register;
        if (plan.insert) {
            const lines = this.port.getLines();
            const line = Math.min(plan.cursor.line, lines.length - 1);
            this.port.moveTo({
                line,
                col: Math.min(plan.cursor.col, (lines[line] ?? '').length),
            });
            this.mode = 'insert';
            this.insertLog = [];
            if (record) this.dot = { keys, insert: this.insertLog };
            return;
        }
        if (isChange) {
            this.port.endChange();
            if (record) this.dot = { keys, insert: [] };
        }
        this.port.moveTo(clampNormal(this.port.getLines(), plan.cursor));
    }

    private repeatLast(): void {
        const dot = this.dot;
        if (!dot || this.replaying) return;
        this.replaying = true;
        try {
            for (const k of dot.keys) this.feed(k);
            if (this.mode === 'insert') {
                for (const raw of dot.insert) this.port.passthrough(raw);
                this.leaveInsert();
            }
        } finally {
            this.replaying = false;
        }
    }
}
