import { OBJECT_KEYS } from './textobjects.ts';

export type Op = 'd' | 'c' | 'y' | '>' | '<';

export interface Cmd {
    count?: number;
    op?: Op;
    kind: 'motion' | 'object' | 'line' | 'simple';
    /** Motion key (`w`, `gg`, `fx`), object (`iw`) or simple command (`x`, `rz`). */
    key: string;
}

export type Parsed =
    | { status: 'need' }
    | { status: 'bad' }
    | { status: 'ok'; cmd: Cmd };

function isOp(k: string): k is Op {
    return k === 'd' || k === 'c' || k === 'y' || k === '>' || k === '<';
}
const MOTIONS = new Set([...'hjklwebWEB0^$G;,% ']);
const FIND = new Set([...'fFtT']);
const SIMPLE = new Set([...'xXDCYSsJpPuiIaAoO.vV']);
const VISUAL_KEYS = new Set([...'vVoyYdxXDcsSC><']);

const NEED: Parsed = { status: 'need' };
const BAD: Parsed = { status: 'bad' };

/** Parses accumulated normal-mode keys into one command, or says more keys are needed. */
export function parse(keys: readonly string[]): Parsed {
    let i = 0;
    const readCount = (): number | undefined => {
        let digits = '';
        for (;;) {
            const k = keys[i];
            if (
                k === undefined ||
                !/^[0-9]$/u.test(k) ||
                (digits === '' && k === '0')
            )
                break;
            digits += k;
            i++;
        }
        return digits === '' ? undefined : Number(digits);
    };
    const motionAt = (): { key: string } | Parsed => {
        const k = keys[i];
        if (k === undefined) return NEED;
        if (FIND.has(k)) {
            const arg = keys[i + 1];
            return arg === undefined ? NEED : { key: k + arg };
        }
        if (k === 'g') {
            const arg = keys[i + 1];
            if (arg === undefined) return NEED;
            return arg === 'g' ? { key: 'gg' } : BAD;
        }
        return MOTIONS.has(k) ? { key: k } : BAD;
    };
    const total = (
        a: number | undefined,
        b: number | undefined,
    ): number | undefined =>
        a === undefined && b === undefined ? undefined : (a ?? 1) * (b ?? 1);

    const count1 = readCount();
    const k = keys[i];
    if (k === undefined) return NEED;

    if (isOp(k)) {
        const op = k;
        i++;
        const count2 = readCount();
        const t = keys[i];
        if (t === undefined) return NEED;
        const count = total(count1, count2);
        if (t === k)
            return { status: 'ok', cmd: { count, op, kind: 'line', key: t } };
        if ((t === 'i' || t === 'a') && op !== '>' && op !== '<') {
            const obj = keys[i + 1];
            if (obj === undefined) return NEED;
            return OBJECT_KEYS.has(obj)
                ? {
                      status: 'ok',
                      cmd: { count, op, kind: 'object', key: t + obj },
                  }
                : BAD;
        }
        const m = motionAt();
        if ('status' in m) return m;
        return { status: 'ok', cmd: { count, op, kind: 'motion', key: m.key } };
    }

    if (k === 'r') {
        const arg = keys[i + 1];
        if (arg === undefined) return NEED;
        return {
            status: 'ok',
            cmd: { count: count1, kind: 'simple', key: `r${arg}` },
        };
    }
    if (SIMPLE.has(k))
        return { status: 'ok', cmd: { count: count1, kind: 'simple', key: k } };
    const m = motionAt();
    if ('status' in m) return m;
    return { status: 'ok', cmd: { count: count1, kind: 'motion', key: m.key } };
}

/** Visual mode: a motion extends the selection; a visual command key ignores its count. */
export function parseVisual(keys: readonly string[]): Parsed {
    let i = 0;
    while (/^[0-9]$/u.test(keys[i] ?? '') && !(i === 0 && keys[i] === '0')) i++;
    const k = keys[i];
    if (k === undefined) return NEED;
    if (VISUAL_KEYS.has(k))
        return { status: 'ok', cmd: { kind: 'simple', key: k } };
    const p = parse(keys);
    if (p.status !== 'ok') return p;
    return p.cmd.kind === 'motion' && !p.cmd.op ? p : BAD;
}
