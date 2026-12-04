import { describe, expect, test } from 'bun:test';

import { harness } from './fake-port.ts';
import {
    planJoin,
    planPaste,
    selectionRange,
    selectionSize,
} from './operators.ts';

/** Runs keys from a cursor and returns the resulting text. */
function run(text: string, at: [number, number], keys: string): string {
    const h = harness(text, { line: at[0], col: at[1] });
    h.keys(keys);
    return h.text();
}

describe('delete with motions', () => {
    const t = 'one two, three (four) five';
    const cases: [string, [number, number], string, string][] = [
        ['dw', [0, 0], 'dw', 'two, three (four) five'],
        ['de', [0, 0], 'de', ' two, three (four) five'],
        ['db', [0, 4], 'db', 'two, three (four) five'],
        ['dW', [0, 4], 'dW', 'one three (four) five'],
        ['dE', [0, 4], 'dE', 'one  three (four) five'],
        ['dB', [0, 9], 'dB', 'one three (four) five'],
        ['df', [0, 0], 'df,', ' three (four) five'],
        ['dt', [0, 0], 'dt,', ', three (four) five'],
        ['dF', [0, 9], 'dFt', 'one three (four) five'],
        ['d0', [0, 4], 'd0', 'two, three (four) five'],
        ['d^', [0, 4], 'd^', 'two, three (four) five'],
        ['d$', [0, 8], 'd$', 'one two,'],
        ['d%', [0, 14], 'd%', 'one two, three five'],
        ['dh', [0, 1], 'dh', 'ne two, three (four) five'],
        ['dl', [0, 0], 'dl', 'ne two, three (four) five'],
        ['x', [0, 0], 'x', 'ne two, three (four) five'],
        ['X', [0, 1], 'X', 'ne two, three (four) five'],
        ['D', [0, 8], 'D', 'one two,'],
    ];
    for (const [name, at, keys, want] of cases) {
        test(name, () => expect(run(t, at, keys)).toBe(want));
    }
});

describe('linewise motions', () => {
    const t = 'a\nb\nc\nd';
    test('dd dj dk dG dgg', () => {
        expect(run(t, [1, 0], 'dd')).toBe('a\nc\nd');
        expect(run(t, [1, 0], 'dj')).toBe('a\nd');
        expect(run(t, [1, 0], 'dk')).toBe('c\nd');
        expect(run(t, [1, 0], 'dG')).toBe('a');
        expect(run(t, [2, 0], 'dgg')).toBe('d');
    });
    test('dj on the last line does nothing', () => {
        expect(run(t, [3, 0], 'dj')).toBe(t);
    });
    test('dd on the only line leaves an empty buffer', () => {
        expect(run('solo', [0, 0], 'dd')).toBe('');
    });
    test('dd on the last line moves the cursor up', () => {
        const h = harness(t, { line: 3, col: 0 });
        h.keys('dd');
        expect(h.port.cursor).toEqual({ line: 2, col: 0 });
    });
});

describe('dw at line ends', () => {
    test('stops at the end of the last word of a line', () => {
        expect(run('foo bar\nbaz', [0, 4], 'dw')).toBe('foo \nbaz');
        expect(run('foo\nbar', [0, 0], 'dw')).toBe('\nbar');
    });
    test('d2w crosses the line break', () => {
        expect(run('a b\nc d', [0, 2], 'd2w')).toBe('a d');
    });
    test('dw at the buffer end', () => {
        expect(run('a bc', [0, 2], 'dw')).toBe('a ');
    });
});

describe('change', () => {
    test('cw behaves like ce', () => {
        expect(run('foo bar', [0, 0], 'cwX<Esc>')).toBe('X bar');
        expect(run('foo bar', [0, 2], 'cwX<Esc>')).toBe('foX bar');
        expect(run('foo bar baz', [0, 0], 'c2wX<Esc>')).toBe('X baz');
    });
    test('dw does take the trailing space', () => {
        expect(run('foo bar', [0, 0], 'dw')).toBe('bar');
    });
    test('cw on a blank behaves like dw', () => {
        expect(run('a   b', [0, 2], 'cwX<Esc>')).toBe('a Xb');
    });
    test('cc ce cb ct c$ C s S', () => {
        expect(run('a\nb', [0, 0], 'ccX<Esc>')).toBe('X\nb');
        expect(run('foo bar', [0, 0], 'ceX<Esc>')).toBe('X bar');
        expect(run('foo bar', [0, 4], 'cbX<Esc>')).toBe('Xbar');
        expect(run('a,b', [0, 0], 'ct,X<Esc>')).toBe('X,b');
        expect(run('foo bar', [0, 3], 'c$X<Esc>')).toBe('fooX');
        expect(run('foo bar', [0, 3], 'CX<Esc>')).toBe('fooX');
        expect(run('abc', [0, 0], 'sX<Esc>')).toBe('Xbc');
        expect(run('abc\nd', [0, 1], 'SX<Esc>')).toBe('X\nd');
    });
    test('s on an empty line still enters insert', () => {
        expect(run('', [0, 0], 'sX<Esc>')).toBe('X');
    });
    test('cj changes two lines into one', () => {
        expect(run('a\nb\nc', [0, 0], 'cjX<Esc>')).toBe('X\nc');
    });
});

describe('yank and paste', () => {
    test('yw p', () => {
        expect(run('ab cd', [0, 0], 'ywP')).toBe('ab ab cd');
        expect(run('ab cd', [0, 0], 'yep')).toBe('aabb cd');
    });
    test('yy p opens a new line', () => {
        expect(run('a\nb', [0, 0], 'yyp')).toBe('a\na\nb');
        expect(run('a\nb', [1, 0], 'yyP')).toBe('a\nb\nb');
    });
    test('dd p moves a line', () => {
        expect(run('a\nb\nc', [0, 0], 'ddp')).toBe('b\na\nc');
    });
    test('x p swaps characters', () => {
        expect(run('ab', [0, 0], 'xp')).toBe('ba');
    });
    test('count paste', () => {
        expect(run('a', [0, 0], 'yy3p')).toBe('a\na\na\na');
        expect(run('ab', [0, 0], 'yl3p')).toBe('aaaab');
    });
    test('Y yanks the line, paste with an empty register does nothing', () => {
        expect(run('a\nb', [0, 0], 'Yjp')).toBe('a\nb\na');
        expect(run('a', [0, 0], 'p')).toBe('a');
    });
    test('paste on an empty line', () => {
        expect(run('x\n', [0, 0], 'ylGp')).toBe('x\nx');
    });
});

describe('counts', () => {
    test('multiplied before and after the operator', () => {
        expect(run('a b c d e f g h', [0, 0], '2d3w')).toBe('g h');
        expect(run('a b c d e', [0, 0], 'd2w')).toBe('c d e');
        expect(run('a b c d e', [0, 0], '2dw')).toBe('c d e');
    });
    test('2dd 3x', () => {
        expect(run('a\nb\nc', [0, 0], '2dd')).toBe('c');
        expect(run('abcdef', [0, 1], '3x')).toBe('aef');
        expect(run('ab', [0, 0], '9x')).toBe('');
        expect(run('a\nb\nc', [0, 0], '9dd')).toBe('');
    });
});

describe('indent', () => {
    test('>> and << over counts', () => {
        expect(run('a\nb\nc', [0, 0], '2>>')).toBe('  a\n  b\nc');
        expect(run('  a\n    b\nc', [0, 0], '3<<')).toBe('a\n  b\nc');
        expect(run('a\n\nb', [0, 0], '3>>')).toBe('  a\n\n  b');
    });
    test('> with a linewise motion', () => {
        expect(run('a\nb\nc', [0, 0], '>j')).toBe('  a\n  b\nc');
    });
});

describe('join and replace', () => {
    test('J joins with one space', () => {
        expect(run('a\n   b', [0, 0], 'J')).toBe('a b');
        expect(run('a \nb', [0, 0], 'J')).toBe('a b');
        expect(run('a\n\nb', [0, 0], 'J')).toBe('a\nb');
        expect(run('a\nb\nc', [0, 0], '3J')).toBe('a b c');
    });
    test('J on the last line does nothing', () => {
        expect(run('a\nb', [1, 0], 'J')).toBe('a\nb');
        expect(planJoin(['a'], 0, 2)).toBeUndefined();
    });
    test('r replaces characters', () => {
        expect(run('abc', [0, 0], 'rx')).toBe('xbc');
        expect(run('abc', [0, 0], '2rx')).toBe('xxc');
        expect(run('abc', [0, 1], '5rx')).toBe('abc');
    });
});

describe('text objects with operators', () => {
    test('d c y', () => {
        expect(run('say "hi there" ok', [0, 7], 'di"')).toBe('say "" ok');
        expect(run('say "hi there" ok', [0, 7], 'da"')).toBe('say ok');
        expect(run('f(a, b)', [0, 3], 'ci(X<Esc>')).toBe('f(X)');
        expect(run('foo bar', [0, 5], 'ciwX<Esc>')).toBe('foo X');
        expect(run('foo bar', [0, 1], 'yiwP')).toBe('foofoo bar');
        expect(run('x {a b} y', [0, 4], 'daB')).toBe('x  y');
    });
    test('unmatched object is a no-op', () => {
        expect(run('f(a', [0, 2], 'di(')).toBe('f(a');
    });
});

describe('plans', () => {
    test('paste ignores an empty register', () => {
        expect(
            planPaste(
                ['a'],
                { line: 0, col: 0 },
                { text: '', linewise: false },
                false,
                1,
            ),
        ).toBeUndefined();
    });
});

describe('selectionRange and selectionSize', () => {
    const lines = ['abc', 'def', ''];
    const p = (line: number, col: number) => ({ line, col });
    test('forward and backward charwise are inclusive', () => {
        const want = { start: p(0, 1), end: p(0, 3), linewise: false };
        expect(selectionRange(lines, p(0, 1), p(0, 2), false)).toEqual(want);
        expect(selectionRange(lines, p(0, 2), p(0, 1), false)).toEqual(want);
    });
    test('multi-line', () => {
        expect(selectionRange(lines, p(0, 2), p(1, 1), false)).toEqual({
            start: p(0, 2),
            end: p(1, 2),
            linewise: false,
        });
        expect(selectionSize(lines, p(0, 2), p(1, 1), false)).toBe('4c');
    });
    test('ending on an empty line stops at its start', () => {
        expect(selectionRange(lines, p(1, 0), p(2, 0), false).end).toEqual(
            p(2, 0),
        );
        expect(selectionSize(lines, p(1, 0), p(2, 0), false)).toBe('4c');
    });
    test('linewise covers whole lines', () => {
        expect(selectionRange(lines, p(1, 1), p(0, 0), true)).toEqual({
            start: p(0, 0),
            end: p(1, 3),
            linewise: true,
        });
        expect(selectionSize(lines, p(1, 1), p(0, 0), true)).toBe('2L');
    });
    test('graphemes count once', () => {
        const g = ['a👍🏽éb'];
        expect(selectionRange(g, p(0, 1), p(0, 1), false).end).toEqual(p(0, 5));
        expect(selectionSize(g, p(0, 0), p(0, 5), false)).toBe('3c');
    });
    test('stale ends are clamped', () => {
        expect(selectionRange(['ab'], p(9, 9), p(0, 0), false)).toEqual({
            start: p(0, 0),
            end: p(0, 2),
            linewise: false,
        });
    });
});
