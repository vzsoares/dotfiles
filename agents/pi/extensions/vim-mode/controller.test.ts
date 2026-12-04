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

describe('visual mode', () => {
    const at = (text: string, line: number, col: number, keys: string) => {
        const h = harness(text, { line, col });
        h.keys(keys);
        return h;
    };

    describe('enter and leave', () => {
        test('v and V enter, vv VV leave, vV Vv switch', () => {
            expect(at('abc', 0, 1, 'v').vim.mode).toBe('visual');
            expect(at('abc', 0, 1, 'V').vim.mode).toBe('vline');
            const vv = at('abc', 0, 1, 'vv');
            expect(vv.vim.mode).toBe('normal');
            expect(vv.text()).toBe('abc');
            expect(at('abc', 0, 1, 'VV').vim.mode).toBe('normal');
            expect(at('abc', 0, 1, 'vV').vim.mode).toBe('vline');
            expect(at('abc', 0, 1, 'Vv').vim.mode).toBe('visual');
        });
        test('a count before v is ignored', () => {
            expect(at('abc', 0, 1, '3v').vim.mode).toBe('visual');
        });
        test('Esc and ctrl+[ leave without reaching pi', () => {
            const h = at('abc', 0, 1, 'v<Esc>');
            expect(h.vim.mode).toBe('normal');
            expect(h.port.passed).toEqual([]);
            h.keys('<Esc>');
            expect(h.port.passed).toEqual(['\x1b']);
            const c = at('abc', 0, 1, 'v<C-[>');
            expect(c.vim.mode).toBe('normal');
            expect(c.port.passed).toEqual([]);
        });
        test('Esc with a pending count stays in visual', () => {
            const h = at('abc', 0, 1, 'v2<Esc>');
            expect(h.vim.mode).toBe('visual');
            h.keys('<Esc>');
            expect(h.vim.mode).toBe('normal');
        });
    });

    describe('charwise selection', () => {
        const cases: [string, string, number, string, string][] = [
            ['forward', 'abcdef', 1, 'vlld', 'aef'],
            ['backward', 'abcdef', 3, 'vhhd', 'aef'],
            ['w', 'foo bar', 0, 'vwd', 'ar'],
            ['e', 'foo bar', 0, 'ved', ' bar'],
            ['$', 'ab cd', 1, 'v$d', 'a'],
            ['count', 'abcdef', 0, 'v2ld', 'def'],
            ['f', 'abxd', 0, 'vfxd', 'd'],
            ['t', 'abxd', 0, 'vtxd', 'xd'],
            ['%', '(a b)', 0, 'v%d', ''],
            ['x', 'abcdef', 1, 'vlx', 'adef'],
            ['0', 'abcdef', 3, 'v0d', 'ef'],
            ['space', 'abcdef', 1, 'v d', 'adef'],
        ];
        for (const [name, text, col, keys, want] of cases) {
            test(name, () => {
                expect(at(text, 0, col, keys).text()).toBe(want);
            });
        }
        test('delete puts the cursor at the selection start', () => {
            expect(at('abcdef', 0, 1, 'vlld').port.cursor).toEqual({
                line: 0,
                col: 1,
            });
        });
        test('; repeats a find', () => {
            expect(at('axbxc', 0, 0, 'vfx;d').text()).toBe('c');
        });
        test('y keeps the text, goes to the start, p pastes charwise', () => {
            const h = at('abcdef', 0, 4, 'vhhy');
            expect(h.text()).toBe('abcdef');
            expect(h.port.cursor).toEqual({ line: 0, col: 2 });
            h.keys('$p');
            expect(h.text()).toBe('abcdefcde');
        });
    });

    describe('multi-line', () => {
        test('vjd joins around the selection', () => {
            expect(at('ab\ncd\nef', 0, 1, 'vjd').text()).toBe('a\nef');
        });
        test('vjy then p pastes charwise', () => {
            const h = at('ab\ncd\nef', 0, 1, 'vjyp');
            expect(h.text()).toBe('abb\ncd\ncd\nef');
        });
        test('ending on an empty line takes no line break', () => {
            expect(at('ab\n\nef', 0, 0, 'vjd').text()).toBe('\nef');
        });
    });

    describe('linewise', () => {
        test('Vjd and Vd on the last line', () => {
            expect(at('a\nb\nc', 0, 0, 'Vjd').text()).toBe('c');
            const h = at('a\nb', 1, 0, 'Vd');
            expect(h.text()).toBe('a');
            expect(h.port.cursor.line).toBe(0);
        });
        test('Vjy then p opens lines below', () => {
            expect(at('a\nb\nc', 0, 0, 'Vjyp').text()).toBe('a\na\nb\nb\nc');
        });
        test('Vc leaves one empty line', () => {
            const h = at('a\nb', 0, 0, 'VcX<Esc>');
            expect(h.text()).toBe('X\nb');
        });
        test('D, X, S, C and Y are linewise from v', () => {
            for (const key of ['D', 'X']) {
                expect(at('ab\ncd', 0, 0, `vl${key}`).text()).toBe('cd');
            }
            for (const key of ['S', 'C']) {
                const h = at('ab\ncd', 0, 0, `vl${key}Z<Esc>`);
                expect(h.text()).toBe('Z\ncd');
            }
            expect(at('ab\ncd', 0, 1, 'vYjp').text()).toBe('ab\ncd\nab');
        });
        test('> and < indent lines', () => {
            expect(at('a', 0, 0, 'V>').text()).toBe('  a');
            expect(at('  a', 0, 2, 'V<').text()).toBe('a');
            expect(at('a\nb', 0, 0, 'Vj>').text()).toBe('  a\n  b');
            expect(at('ab', 0, 0, 'v>').text()).toBe('  ab');
        });
    });

    describe('change', () => {
        test('vlc enters INSERT and replaces the selection', () => {
            const h = at('abc', 0, 0, 'vlcX');
            expect(h.vim.mode).toBe('insert');
            h.keys('<Esc>');
            expect(h.text()).toBe('Xc');
            expect(h.vim.mode).toBe('normal');
        });
        test('s is charwise', () => {
            expect(at('abc', 0, 0, 'vlsX<Esc>').text()).toBe('Xc');
        });
        test('c on an empty selection still inserts', () => {
            const h = at('', 0, 0, 'vcX<Esc>');
            expect(h.text()).toBe('X');
        });
    });

    test('o swaps the ends', () => {
        const h = at('abcdef', 0, 1, 'vllo');
        expect(h.port.cursor).toEqual({ line: 0, col: 1 });
        h.keys('d');
        expect(h.text()).toBe('aef');
    });

    describe('undo and dot', () => {
        test('one u undoes a selection operator', () => {
            const h = at('abc', 0, 0, 'vldu');
            expect(h.text()).toBe('abc');
        });
        test('. repeats the last NORMAL change, not the visual one', () => {
            expect(at('abcdef', 0, 0, 'xvld.').text()).toBe('ef');
            const h = at('abcdef', 0, 0, 'xvcfoo<Esc>.');
            expect(h.text()).toBe('focdef');
        });
    });

    describe('guards', () => {
        test('k on line 0 and j on the last line send no arrow', () => {
            const h = at('a\nb', 0, 0, 'vk');
            expect(h.port.arrows).toEqual([]);
            expect(h.port.cursor).toEqual({ line: 0, col: 0 });
            const g = at('a\nb', 1, 0, 'vj');
            expect(g.port.arrows).toEqual([]);
            expect(g.port.cursor).toEqual({ line: 1, col: 0 });
        });
        test('5j stops at the last line', () => {
            const h = at('a\nb\nc', 0, 0, 'v5j');
            expect(h.port.cursor.line).toBe(2);
            expect(h.port.arrows).toHaveLength(2);
        });
        test('arrow keys extend the selection', () => {
            const h = at('abcd', 0, 0, 'v');
            h.vim.handleKey('\x1b[C');
            h.vim.handleKey('\x1b[C');
            h.keys('d');
            expect(h.text()).toBe('d');
            const up = at('ab', 0, 0, 'v');
            up.vim.handleKey('\x1b[A');
            expect(up.port.arrows).toEqual([]);
            expect(up.vim.mode).toBe('visual');
        });
    });

    describe('swallowed and pass-through keys', () => {
        test('unmapped keys change nothing and stay in visual', () => {
            for (const keys of ['vz', 'vi', 'vp', 'vrx', 'vJ', 'vu', 'v.']) {
                const h = at('abc', 0, 1, keys);
                expect(h.text()).toBe('abc');
                expect(h.vim.mode).toBe('visual');
            }
        });
        test('Enter submits and returns to INSERT', () => {
            const h = at('abc', 0, 1, 'v<CR>');
            expect(h.port.submitted).toBe(1);
            expect(h.vim.mode).toBe('insert');
        });
        test('other control keys leave visual and pass through', () => {
            const h = at('abc', 0, 1, 'v');
            h.vim.handleKey('\x03');
            expect(h.vim.mode).toBe('normal');
            expect(h.port.passed).toEqual(['\x03']);
        });
    });

    describe('robustness', () => {
        test('a shrunk buffer does not throw', () => {
            for (const key of ['d', 'y', 'c']) {
                const h = at('abc\ndef\nghi', 2, 2, 'v');
                h.port.lines = ['x'];
                expect(() => h.keys(key)).not.toThrow();
            }
        });
        test('empty buffer', () => {
            for (const keys of ['vd', 'vy', 'Vd', 'Vy', 'vc', 'vx', 'Vc']) {
                const h = at('', 0, 0, keys);
                expect(h.text()).toBe('');
            }
        });
        test('reset clears visual state', () => {
            const h = at('abc', 0, 0, 'v');
            h.vim.reset();
            expect(h.vim.mode).toBe('insert');
            expect(h.vim.label).toBe('INSERT');
        });
        test('Kitty CSI-u keys behave like plain bytes', () => {
            const h = at('abcdef', 0, 1, '');
            for (const k of ['v', 'l', 'l', 'd']) h.vim.handleKey(kitty(k));
            expect(h.text()).toBe('aef');
            const y = at('abc', 0, 0, '');
            for (const k of ['V', 'y']) y.vim.handleKey(kitty(k));
            expect(y.vim.mode).toBe('normal');
        });
    });

    test('label tracks the selection', () => {
        const h = at('abc\ndef', 0, 0, 'v');
        expect(h.vim.label).toBe('VISUAL 1c');
        h.keys('l');
        expect(h.vim.label).toBe('VISUAL 2c');
        h.keys('V');
        expect(h.vim.label).toBe('V-LINE 1L');
        h.keys('j');
        expect(h.vim.label).toBe('V-LINE 2L');
    });
});
