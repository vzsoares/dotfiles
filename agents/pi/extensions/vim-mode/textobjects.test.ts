import { describe, expect, test } from 'bun:test';

import { selectObject } from './textobjects.ts';

function sel(
    text: string,
    at: [number, number],
    key: string,
): string | undefined {
    const lines = text.split('\n');
    const r = selectObject(lines, { line: at[0], col: at[1] }, key);
    if (!r) return undefined;
    const { start, end } = r;
    if (start.line === end.line)
        return (lines[start.line] ?? '').slice(start.col, end.col);
    const out = [(lines[start.line] ?? '').slice(start.col)];
    for (let l = start.line + 1; l < end.line; l++) out.push(lines[l] ?? '');
    out.push((lines[end.line] ?? '').slice(0, end.col));
    return out.join('\n');
}

describe('words', () => {
    const t = 'foo  bar.baz qux';
    test('iw', () => {
        expect(sel(t, [0, 1], 'iw')).toBe('foo');
        expect(sel(t, [0, 3], 'iw')).toBe('  ');
        expect(sel(t, [0, 8], 'iw')).toBe('.');
        expect(sel(t, [0, 9], 'iw')).toBe('baz');
        expect(sel('', [0, 0], 'iw')).toBeUndefined();
    });
    test('aw takes trailing space, else leading', () => {
        expect(sel(t, [0, 0], 'aw')).toBe('foo  ');
        expect(sel(t, [0, 14], 'aw')).toBe(' qux');
        expect(sel('solo', [0, 1], 'aw')).toBe('solo');
    });
    test('aw on blanks takes the next word', () => {
        expect(sel(t, [0, 3], 'aw')).toBe('  bar');
    });
    test('iW and aW treat punctuation as part of the word', () => {
        expect(sel(t, [0, 6], 'iW')).toBe('bar.baz');
        expect(sel(t, [0, 6], 'aW')).toBe('bar.baz ');
    });
    test('multibyte', () => {
        expect(sel('a 😀😀 b', [0, 2], 'iw')).toBe('😀😀');
    });
});

describe('quotes', () => {
    const t = 'say "hi there" and \'yo\' ok';
    test('inner and around', () => {
        expect(sel(t, [0, 7], 'i"')).toBe('hi there');
        expect(sel(t, [0, 7], 'a"')).toBe('"hi there" ');
        expect(sel(t, [0, 20], "i'")).toBe('yo');
        expect(sel(t, [0, 20], "a'")).toBe("'yo' ");
    });
    test('cursor on a delimiter', () => {
        expect(sel(t, [0, 4], 'i"')).toBe('hi there');
        expect(sel(t, [0, 13], 'i"')).toBe('hi there');
    });
    test('outside any pair does nothing', () => {
        expect(sel(t, [0, 1], 'i"')).toBeUndefined();
        expect(sel('one "two', [0, 5], 'i"')).toBeUndefined();
    });
    test('escaped quote does not close', () => {
        expect(sel('a "b\\"c" d', [0, 3], 'i"')).toBe('b\\"c');
    });
    test('around falls back to leading space at line end', () => {
        expect(sel('x "y"', [0, 3], 'a"')).toBe(' "y"');
    });
});

describe('brackets', () => {
    test('inner and around', () => {
        expect(sel('f(a, b)', [0, 3], 'i(')).toBe('a, b');
        expect(sel('f(a, b)', [0, 3], 'a(')).toBe('(a, b)');
        expect(sel('f(a, b)', [0, 3], 'ib')).toBe('a, b');
        expect(sel('x{a}', [0, 2], 'iB')).toBe('a');
        expect(sel('x[a]', [0, 2], 'i]')).toBe('a');
        expect(sel('x[a]', [0, 2], 'a[')).toBe('[a]');
    });
    test('cursor on a delimiter', () => {
        expect(sel('f(a)', [0, 1], 'i(')).toBe('a');
        expect(sel('f(a)', [0, 3], 'i)')).toBe('a');
    });
    test('nested picks the nearest enclosing pair', () => {
        expect(sel('(a (b) c)', [0, 5], 'i(')).toBe('b');
        expect(sel('(a (b) c)', [0, 7], 'i(')).toBe('a (b) c');
        expect(sel('(a (b) c)', [0, 1], 'i(')).toBe('a (b) c');
    });
    test('cursor outside any pair or unmatched does nothing', () => {
        expect(sel('x (a) y', [0, 0], 'i(')).toBeUndefined();
        expect(sel('x (a y', [0, 3], 'i(')).toBeUndefined();
        expect(sel('x a) y', [0, 2], 'i(')).toBeUndefined();
    });
    test('spans lines', () => {
        expect(sel('{\n  a\n}', [1, 2], 'i{')).toBe('\n  a\n');
        expect(sel('{\n  a\n}', [1, 2], 'a{')).toBe('{\n  a\n}');
    });
    test('empty pair', () => {
        expect(sel('f()', [0, 1], 'i(')).toBe('');
    });
});
