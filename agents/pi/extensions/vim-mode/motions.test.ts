import { describe, expect, test } from 'bun:test';

import { motion } from './motions.ts';
import type { Find, Pos } from './types.ts';

function go(
    text: string,
    at: [number, number],
    key: string,
    count?: number,
    lastFind?: Find,
) {
    const lines = text.split('\n');
    const cur: Pos = { line: at[0], col: at[1] };
    const m = motion(lines, cur, key, count, { lastFind });
    return m ? [m.pos.line, m.pos.col] : undefined;
}

describe('word motions', () => {
    const t = 'foo bar.baz  qux';
    test('w stops at class changes', () => {
        expect(go(t, [0, 0], 'w')).toEqual([0, 4]);
        expect(go(t, [0, 4], 'w')).toEqual([0, 7]);
        expect(go(t, [0, 7], 'w')).toEqual([0, 8]);
        expect(go(t, [0, 8], 'w')).toEqual([0, 13]);
    });
    test('W skips punctuation', () => {
        expect(go(t, [0, 4], 'W')).toEqual([0, 13]);
    });
    test('count', () => {
        expect(go(t, [0, 0], 'w', 3)).toEqual([0, 8]);
    });
    test('w crosses lines and stops on an empty line', () => {
        expect(go('ab\ncd', [0, 0], 'w')).toEqual([1, 0]);
        expect(go('ab\n\ncd', [0, 0], 'w')).toEqual([1, 0]);
        expect(go('ab\n\ncd', [1, 0], 'w')).toEqual([2, 0]);
    });
    test('w at the buffer end runs to the line end', () => {
        expect(go('ab cd', [0, 3], 'w')).toEqual([0, 5]);
    });
    test('e', () => {
        expect(go(t, [0, 0], 'e')).toEqual([0, 2]);
        expect(go(t, [0, 2], 'e')).toEqual([0, 6]);
        expect(go(t, [0, 0], 'e', 2)).toEqual([0, 6]);
        expect(go(t, [0, 15], 'e')).toBeUndefined();
    });
    test('E', () => {
        expect(go(t, [0, 4], 'E')).toEqual([0, 10]);
    });
    test('b and B', () => {
        expect(go(t, [0, 13], 'b')).toEqual([0, 8]);
        expect(go(t, [0, 8], 'b')).toEqual([0, 7]);
        expect(go(t, [0, 13], 'B')).toEqual([0, 4]);
        expect(go(t, [0, 0], 'b')).toBeUndefined();
        expect(go('ab\ncd', [1, 0], 'b')).toEqual([0, 0]);
    });
    test('multibyte, emoji and tabs', () => {
        expect(go('héllo wörld', [0, 0], 'w')).toEqual([0, 6]);
        expect(go('a😀b c', [0, 0], 'w')).toEqual([0, 1]);
        expect(go('a😀b c', [0, 1], 'l')).toEqual([0, 3]);
        expect(go('a\tb', [0, 0], 'w')).toEqual([0, 2]);
    });
    test('one-char buffer', () => {
        expect(go('x', [0, 0], 'e')).toBeUndefined();
        expect(go('x', [0, 0], 'b')).toBeUndefined();
        expect(go('x', [0, 0], 'w')).toEqual([0, 1]);
    });
});

describe('line motions', () => {
    test('0 ^ $', () => {
        expect(go('  foo bar', [0, 5], '0')).toEqual([0, 0]);
        expect(go('  foo bar', [0, 5], '^')).toEqual([0, 2]);
        expect(go('  foo bar', [0, 0], '$')).toEqual([0, 8]);
        expect(go('a\nbcd\nef', [0, 0], '$', 2)).toEqual([1, 2]);
    });
    test('empty lines', () => {
        expect(go('', [0, 0], '$')).toEqual([0, 0]);
        expect(go('', [0, 0], '^')).toEqual([0, 0]);
        expect(go('', [0, 0], 'l')).toBeUndefined();
        expect(go('', [0, 0], 'h')).toBeUndefined();
    });
    test('h and l stay on the line', () => {
        expect(go('abc', [0, 1], 'h')).toEqual([0, 0]);
        expect(go('abc', [0, 0], 'h')).toBeUndefined();
        expect(go('abc', [0, 0], 'l', 5)).toEqual([0, 3]);
    });
    test('gg and G with counts', () => {
        const t = '  a\nb\nc\nd';
        expect(go(t, [2, 0], 'gg')).toEqual([0, 2]);
        expect(go(t, [0, 0], 'G')).toEqual([3, 0]);
        expect(go(t, [0, 0], 'G', 2)).toEqual([1, 0]);
        expect(go(t, [3, 0], 'gg', 3)).toEqual([2, 0]);
        expect(go(t, [0, 0], 'G', 99)).toEqual([3, 0]);
    });
});

describe('find motions', () => {
    const t = 'a,b,c,d';
    test('f F t T', () => {
        expect(go(t, [0, 0], 'f,')).toEqual([0, 1]);
        expect(go(t, [0, 0], 'f,', 2)).toEqual([0, 3]);
        expect(go(t, [0, 6], 'F,')).toEqual([0, 5]);
        expect(go(t, [0, 0], 't,')).toEqual([0, 0]);
        expect(go(t, [0, 0], 't,', 2)).toEqual([0, 2]);
        expect(go(t, [0, 6], 'T,')).toEqual([0, 6]);
        expect(go(t, [0, 0], 'fz')).toBeUndefined();
        expect(go(t, [0, 0], 'f,', 9)).toBeUndefined();
    });
    test('; repeats and , reverses', () => {
        const f: Find = { kind: 'f', ch: ',' };
        expect(go(t, [0, 1], ';', 1, f)).toEqual([0, 3]);
        expect(go(t, [0, 3], ',', 1, f)).toEqual([0, 1]);
        expect(go(t, [0, 1], ';', 1, undefined)).toBeUndefined();
    });
    test('; after t skips the adjacent match', () => {
        const f: Find = { kind: 't', ch: ',' };
        expect(go(t, [0, 0], ';', 1, f)).toEqual([0, 2]);
        expect(go(t, [0, 2], ';', 1, f)).toEqual([0, 4]);
    });
    test('f over emoji', () => {
        expect(go('a😀b', [0, 0], 'fb')).toEqual([0, 3]);
        expect(go('a😀b', [0, 0], 'f😀')).toEqual([0, 1]);
    });
});

describe('%', () => {
    test('matches on and before a bracket', () => {
        expect(go('f(a[b]c)', [0, 1], '%')).toEqual([0, 7]);
        expect(go('f(a[b]c)', [0, 7], '%')).toEqual([0, 1]);
        expect(go('f(a[b]c)', [0, 0], '%')).toEqual([0, 7]);
        expect(go('f(a[b]c)', [0, 3], '%')).toEqual([0, 5]);
    });
    test('spans lines', () => {
        expect(go('{\n  x\n}', [0, 0], '%')).toEqual([2, 0]);
        expect(go('{\n  x\n}', [2, 0], '%')).toEqual([0, 0]);
    });
    test('unmatched and none', () => {
        expect(go('(a', [0, 0], '%')).toBeUndefined();
        expect(go('abc', [0, 0], '%')).toBeUndefined();
    });
});
