import { describe, expect, test } from 'bun:test';

import { makeVimEditor } from './test-env.ts';

function keys(editor: { handleInput(d: string): void }, seq: string): void {
    for (const k of seq.match(/<Esc>|<CR>|[\s\S]/gu) ?? []) {
        editor.handleInput(k === '<Esc>' ? '\x1b' : k === '<CR>' ? '\r' : k);
    }
}

describe('VimEditor', () => {
    test('starts in INSERT and shows the label', () => {
        const editor = makeVimEditor();
        expect(editor.vimMode).toBe('insert');
        expect(editor.render(40).at(-1)).toContain('INSERT');
        keys(editor, '<Esc>');
        expect(editor.vimMode).toBe('normal');
        expect(editor.render(40).at(-1)).toContain('NORMAL');
    });
    test('Esc, dd, i, text, Esc, u against the real editor', () => {
        const editor = makeVimEditor();
        keys(editor, 'hello<Esc>');
        keys(editor, 'dd');
        expect(editor.getText()).toBe('');
        keys(editor, 'u');
        expect(editor.getText()).toBe('hello');
        keys(editor, 'ibig <Esc>');
        expect(editor.getText()).toContain('big ');
        keys(editor, 'u');
        expect(editor.getText()).toBe('hello');
    });
    test('motions and operators run over wrapped multi-line text', () => {
        const editor = makeVimEditor();
        editor.insertTextAtCursor('one two\nthree four\nfive');
        keys(editor, '<Esc>ggwcwTWO<Esc>jdwx');
        expect(editor.getText()).toBe('one TWO\nthree\nfive');
    });
    test('dot repeat over the real editor', () => {
        const editor = makeVimEditor();
        editor.insertTextAtCursor('a b c');
        keys(editor, '<Esc>0xw.');
        expect(editor.getText()).toBe('  c');
    });
    test('Esc in NORMAL with nothing pending reaches the app handler', () => {
        const editor = makeVimEditor();
        let escapes = 0;
        editor.onEscape = () => {
            escapes++;
        };
        keys(editor, '<Esc>');
        expect(escapes).toBe(0);
        keys(editor, '<Esc>');
        expect(escapes).toBe(1);
        keys(editor, 'd<Esc>');
        expect(escapes).toBe(1);
    });
    test('Enter in NORMAL submits and returns to INSERT', () => {
        const editor = makeVimEditor();
        const sent: string[] = [];
        editor.onSubmit = (t) => {
            sent.push(t);
        };
        keys(editor, 'hi<Esc><CR>');
        expect(sent).toEqual(['hi']);
        expect(editor.vimMode).toBe('insert');
    });
    test('x on a paste marker deletes it whole and u restores it', () => {
        const editor = makeVimEditor();
        const block = Array.from({ length: 20 }, (_, i) => `l${i}`).join('\n');
        editor.handleInput(`\x1b[200~${block}\x1b[201~`);
        keys(editor, ' tail<Esc>0x');
        expect(editor.getText()).toBe(' tail');
        expect(editor.getExpandedText()).toBe(' tail');
        keys(editor, 'u');
        expect(editor.getExpandedText()).toBe(`${block} tail`);
    });
    test('the label shows the visual selection size', () => {
        const editor = makeVimEditor();
        editor.insertTextAtCursor('abc\ndef');
        keys(editor, '<Esc>ggv');
        expect(editor.render(40).at(-1)).toContain('VISUAL 1c');
        keys(editor, 'l');
        expect(editor.render(40).at(-1)).toContain('VISUAL 2c');
        keys(editor, 'V');
        expect(editor.render(40).at(-1)).toContain('V-LINE 1L');
        keys(editor, 'j');
        expect(editor.render(40).at(-1)).toContain('V-LINE 2L');
        keys(editor, '<Esc>');
        expect(editor.render(40).at(-1)).toContain('NORMAL');
        keys(editor, 'v');
        expect(() => editor.render(8)).not.toThrow();
    });
    test('vld over a paste marker deletes it whole and u restores it', () => {
        const editor = makeVimEditor();
        const block = Array.from({ length: 20 }, (_, i) => `l${i}`).join('\n');
        editor.handleInput(`\x1b[200~${block}\x1b[201~`);
        keys(editor, ' tail<Esc>0vld');
        expect(editor.getText()).toBe('tail');
        expect(editor.getExpandedText()).toBe('tail');
        keys(editor, 'u');
        expect(editor.getExpandedText()).toBe(`${block} tail`);
    });
});
