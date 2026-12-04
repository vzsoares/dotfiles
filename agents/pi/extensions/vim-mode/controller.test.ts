import { describe, expect, test } from 'bun:test';

import { harness } from './fake-port.ts';

const kitty = (ch: string) => `\x1b[${ch.codePointAt(0)}u`;

describe('modes', () => {
    test('i a I A o O enter insert', () => {
        for (const key of ['i', 'a', 'I', 'A', 'o', 'O']) {
            const h = harness('abc', { line: 0, col: 1 });
            h.keys(key);
            expect(h.vim.mode).toBe('insert');
        }
    });
    test('insert positions', () => {
        const at = (key: string) => {
            const h = harness('  abc', { line: 0, col: 3 });
            h.keys(`${key}X<Esc>`);
            return h.text();
        };
        expect(at('i')).toBe('  aXbc');
        expect(at('a')).toBe('  abXc');
        expect(at('I')).toBe('  Xabc');
        expect(at('A')).toBe('  abcX');
    });
    test('o and O open lines', () => {
        const a = harness('a\nb', { line: 0, col: 0 });
        a.keys('oX<Esc>');
        expect(a.text()).toBe('a\nX\nb');
        const b = harness('a\nb', { line: 1, col: 0 });
        b.keys('OX<Esc>');
        expect(b.text()).toBe('a\nX\nb');
    });
    test('Esc steps the cursor left but not past column 0', () => {
        const h = harness('', undefined, 'insert');
        h.keys('abc<Esc>');
        expect(h.vim.mode).toBe('normal');
        expect(h.port.cursor).toEqual({ line: 0, col: 2 });
        const z = harness('', undefined, 'insert');
        z.keys('<Esc>');
        expect(z.port.cursor).toEqual({ line: 0, col: 0 });
        expect(z.port.passed).toEqual([]);
    });
    test('ctrl+[ leaves insert like Esc', () => {
        const h = harness('', undefined, 'insert');
        h.keys('ab<C-[>');
        expect(h.vim.mode).toBe('normal');
    });
    test('a at the last char appends after it', () => {
        const h = harness('abc', { line: 0, col: 2 });
        h.keys('aX<Esc>');
        expect(h.text()).toBe('abcX');
    });
    test('INSERT passes every key through', () => {
        const h = harness('', undefined, 'insert');
        h.keys('dd jk');
        expect(h.text()).toBe('dd jk');
    });
});

describe('escape in normal mode', () => {
    test('with nothing pending it reaches pi', () => {
        const h = harness('abc');
        h.keys('<Esc>');
        expect(h.port.passed).toEqual(['\x1b']);
    });
    test('with pending state it only cancels', () => {
        const h = harness('abc def', { line: 0, col: 0 });
        h.keys('d<Esc>');
        expect(h.port.passed).toEqual([]);
        h.keys('w');
        expect(h.text()).toBe('abc def');
        h.keys('2<Esc>x');
        expect(h.text()).toBe('abc ef');
        h.keys('f<Esc>');
        expect(h.port.passed).toEqual([]);
    });
});

describe('pass-through in normal mode', () => {
    test('control and CSI sequences reach the editor', () => {
        const h = harness('abc');
        const seqs = [
            '\x03',
            '\x04',
            '\x07',
            '\x0c',
            '\x10',
            '\x1b[Z',
            '\x0f',
            '\x14',
            '\x1b\r',
            '\x1b[200~paste\x1b[201~',
            '\x1b[5~',
            '\x1b[1;2A',
            '\t',
        ];
        for (const s of seqs) h.vim.handleKey(s);
        expect(h.port.passed).toEqual(seqs);
        expect(h.vim.mode).toBe('normal');
    });
    test('unmapped printable keys are swallowed', () => {
        const h = harness('abc', { line: 0, col: 0 });
        h.keys('QZ@#&');
        expect(h.text()).toBe('abc');
        expect(h.port.passed).toEqual([]);
    });
    test('an unmapped key resets a half-typed command', () => {
        const h = harness('abc def', { line: 0, col: 0 });
        h.keys('dQw');
        expect(h.text()).toBe('abc def');
        expect(h.port.cursor.col).toBe(4);
    });
    test('arrows move and pending is dropped', () => {
        const h = harness('abc', { line: 0, col: 0 });
        h.keys('d');
        h.vim.handleKey('\x1b[C');
        h.keys('x');
        expect(h.text()).toBe('ac');
    });
    test('j and k pass the editor up and down', () => {
        const h = harness('a\nb\nc', { line: 0, col: 0 });
        h.keys('2j');
        expect(h.port.cursor.line).toBe(2);
        h.keys('k');
        expect(h.port.cursor.line).toBe(1);
    });
});

describe('Enter submits and resets', () => {
    test('Enter in normal passes through and returns to insert', () => {
        const h = harness('abc');
        h.vim.handleKey('\r');
        expect(h.port.submitted).toBe(1);
        expect(h.vim.mode).toBe('insert');
        h.keys('dd');
        expect(h.text()).toBe('dd');
    });
    test('reset clears the undo history', () => {
        const h = harness('abc', { line: 0, col: 0 });
        h.keys('x');
        h.vim.reset();
        h.vim.mode = 'normal';
        h.keys('u');
        expect(h.text()).toBe('bc');
    });
});

describe('dot repeat', () => {
    test('repeats cwfoo<Esc>', () => {
        const h = harness('aa bb cc', { line: 0, col: 0 });
        h.keys('cwfoo<Esc>w.w.');
        expect(h.text()).toBe('foo foo foo');
    });
    test('repeats A text<Esc>', () => {
        const h = harness('a\nb', { line: 0, col: 0 });
        h.keys('A x<Esc>j.');
        expect(h.text()).toBe('a x\nb x');
    });
    test('repeats operators and counts', () => {
        const h = harness('a b c d e f', { line: 0, col: 0 });
        h.keys('d2w.');
        expect(h.text()).toBe('e f');
        const x = harness('abcdef', { line: 0, col: 0 });
        x.keys('x..');
        expect(x.text()).toBe('def');
    });
    test('repeats paste and indent', () => {
        const h = harness('a', { line: 0, col: 0 });
        h.keys('yyp.');
        expect(h.text()).toBe('a\na\na');
        const i = harness('a\nb', { line: 0, col: 0 });
        i.keys('>>j.');
        expect(i.text()).toBe('  a\n  b');
    });
    test('does nothing before any change', () => {
        const h = harness('abc', { line: 0, col: 0 });
        h.keys('.');
        expect(h.text()).toBe('abc');
    });
    test('yank is not a change', () => {
        const h = harness('abc abc', { line: 0, col: 0 });
        h.keys('xwyl.');
        expect(h.text()).toBe('bc bc');
    });
});

describe('undo', () => {
    test('u undoes one whole change', () => {
        const h = harness('foo bar baz', { line: 0, col: 0 });
        h.keys('cwX<Esc>');
        h.keys('wdw');
        expect(h.text()).toBe('X baz');
        h.keys('u');
        expect(h.text()).toBe('X bar baz');
        h.keys('u');
        expect(h.text()).toBe('foo bar baz');
        h.keys('u');
        expect(h.text()).toBe('foo bar baz');
    });
    test('an insert session with typing is one undo', () => {
        const h = harness('', undefined, 'normal');
        h.keys('ihello world<Esc>');
        h.keys('u');
        expect(h.text()).toBe('');
    });
    test('u skips changes that did nothing', () => {
        const h = harness('abc', { line: 0, col: 0 });
        h.keys('x');
        h.keys('ia<Esc>');
        h.keys('u');
        expect(h.text()).toBe('bc');
    });
});

describe('kitty keyboard protocol', () => {
    test('CSI-u keys behave like plain bytes', () => {
        const h = harness('foo bar', { line: 0, col: 0 });
        const send = (s: string) => {
            for (const ch of s) h.vim.handleKey(kitty(ch));
        };
        send('cw');
        expect(h.vim.mode).toBe('insert');
        h.vim.handleKey(kitty('X'));
        h.vim.handleKey('\x1b[27u');
        expect(h.vim.mode).toBe('normal');
        send('w');
        send('dw');
        expect(h.text()).toBe('X ');
    });
    test('shifted keys decode through the shifted codepoint', () => {
        const h = harness('abc', { line: 0, col: 0 });
        h.vim.handleKey('\x1b[97:65;2u');
        expect(h.vim.mode).toBe('insert');
    });
    test('ctrl-modified CSI-u keys pass through', () => {
        const h = harness('abc');
        h.vim.handleKey('\x1b[100;5u');
        expect(h.port.passed).toEqual(['\x1b[100;5u']);
    });
});

describe('review fixes', () => {
    test('dw on a last word keeps the next line and its indent', () => {
        const h = harness('foo bar\n  baz', { line: 0, col: 4 });
        h.keys('dw');
        expect(h.text()).toBe('foo \n  baz');
    });
    test('Esc closes an open autocomplete without leaving INSERT', () => {
        const h = harness('/he', undefined, 'insert');
        h.port.autocomplete = true;
        h.keys('<Esc>');
        expect(h.vim.mode).toBe('insert');
        expect(h.port.passed).toEqual(['\x1b']);
    });
});
