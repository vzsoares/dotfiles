import { describe, expect, test } from 'bun:test';
import { readFileSync } from 'node:fs';

import { makeEditor, makePort } from './test-env.ts';

describe('moveTo', () => {
    test('across lines and back', () => {
        const { editor, port } = makePort('one\ntwo\nthree');
        port.moveTo({ line: 0, col: 1 });
        expect(editor.getCursor()).toEqual({ line: 0, col: 1 });
        port.moveTo({ line: 2, col: 3 });
        expect(editor.getCursor()).toEqual({ line: 2, col: 3 });
        port.moveTo({ line: 1, col: 0 });
        expect(editor.getCursor()).toEqual({ line: 1, col: 0 });
    });
    test('over a wrapped long line', () => {
        const long = 'word '.repeat(60).trim();
        const { editor, port } = makePort(`${long}\nend`);
        editor.render(40);
        port.moveTo({ line: 0, col: 150 });
        expect(editor.getCursor()).toEqual({ line: 0, col: 150 });
        port.moveTo({ line: 1, col: 1 });
        expect(editor.getCursor()).toEqual({ line: 1, col: 1 });
    });
    test('a target inside a grapheme stops without looping', () => {
        const { editor, port } = makePort('a👨‍👩‍👧b');
        port.moveTo({ line: 0, col: 0 });
        port.moveTo({ line: 0, col: 3 });
        const col = editor.getCursor().col;
        expect(col).toBeGreaterThanOrEqual(3);
        expect(col).toBe('a👨‍👩‍👧'.length);
    });
});

describe('replaceRange', () => {
    test('replaces text and reports it', () => {
        const { editor, port } = makePort('hello world');
        port.replaceRange({ line: 0, col: 6 }, { line: 0, col: 11 }, 'there');
        expect(editor.getText()).toBe('hello there');
    });
    test('deletes across lines', () => {
        const { editor, port } = makePort('ab\ncd\nef');
        port.replaceRange({ line: 0, col: 1 }, { line: 2, col: 1 }, '');
        expect(editor.getText()).toBe('af');
    });
    test('inserts multi-line text', () => {
        const { editor, port } = makePort('ab');
        port.replaceRange({ line: 0, col: 1 }, { line: 0, col: 1 }, '\nX\n');
        expect(editor.getText()).toBe('a\nX\nb');
    });
    test('emoji and combining characters delete as units', () => {
        const { editor, port } = makePort('a😀éb');
        port.replaceRange({ line: 0, col: 1 }, { line: 0, col: 3 }, '');
        expect(editor.getText()).toBe('aéb');
        port.replaceRange({ line: 0, col: 1 }, { line: 0, col: 3 }, '');
        expect(editor.getText()).toBe('ab');
    });
});

describe('paste markers', () => {
    const block = Array.from({ length: 20 }, (_, i) => `line ${i}`).join('\n');
    function withPaste() {
        const editor = makeEditor();
        editor.handleInput(`\x1b[200~${block}\x1b[201~`);
        return editor;
    }
    test('a marker is a single unit and the registry stays consistent', () => {
        const editor = withPaste();
        const marker = editor.getText();
        expect(marker).toMatch(/^\[paste #\d+ \+\d+ lines\]$/);
        expect(editor.getExpandedText()).toBe(block);
        editor.insertTextAtCursor(' tail');
        const { port } = makePortFor(editor);
        port.replaceRange({ line: 0, col: 0 }, { line: 0, col: 1 }, '');
        expect(editor.getText()).toBe(' tail');
        expect(editor.getExpandedText()).toBe(' tail');
    });
    test('moving over and deleting after a marker keeps it expandable', () => {
        const editor = withPaste();
        editor.insertTextAtCursor(' tail');
        const { port } = makePortFor(editor);
        port.replaceRange(
            { line: 0, col: editor.getText().length - 4 },
            { line: 0, col: editor.getText().length },
            '',
        );
        expect(editor.getText()).toMatch(/\] $/);
        expect(editor.getExpandedText()).toBe(`${block} `);
    });
});

describe('undoChange', () => {
    test('one vim change then one undo restores the text exactly', () => {
        const { editor, port } = makePort('foo bar baz');
        const before = editor.getText();
        port.beginChange();
        port.replaceRange({ line: 0, col: 4 }, { line: 0, col: 7 }, 'QUUX');
        port.endChange();
        expect(editor.getText()).toBe('foo QUUX baz');
        port.undoChange();
        expect(editor.getText()).toBe(before);
    });
    test('two changes undo one at a time', () => {
        const { editor, port } = makePort('abcdef');
        port.beginChange();
        port.replaceRange({ line: 0, col: 0 }, { line: 0, col: 1 }, '');
        port.endChange();
        port.beginChange();
        port.replaceRange({ line: 0, col: 0 }, { line: 0, col: 1 }, '');
        port.endChange();
        expect(editor.getText()).toBe('cdef');
        port.undoChange();
        expect(editor.getText()).toBe('bcdef');
        port.undoChange();
        expect(editor.getText()).toBe('abcdef');
    });
    test('a multi-edit insert session undoes together', () => {
        const { editor, port } = makePort('abc');
        port.beginChange();
        port.replaceRange({ line: 0, col: 0 }, { line: 0, col: 3 }, '');
        for (const ch of 'hello world') port.passthrough(ch);
        port.endChange();
        port.undoChange();
        expect(editor.getText()).toBe('abc');
    });
    test('with nothing to undo it leaves the text alone', () => {
        const { editor, port } = makePort('abc');
        port.undoChange();
        expect(editor.getText()).toBe('abc');
    });
});

describe('public API only', () => {
    test('the adapter never calls setText or touches private state', () => {
        const src = readFileSync(
            new URL('./editor-port.ts', import.meta.url),
            'utf8',
        ).replace(/\/\*[\s\S]*?\*\//g, '');
        expect(src).not.toMatch(/setText\s*\(/);
        expect(src).not.toMatch(
            /\['(state|undoStack|pastes)'\]|\.state\b|\.undoStack\b|\.pastes\b/,
        );
    });
});

import type { Editor } from '@earendil-works/pi-tui';

import { EditorPort } from './editor-port.ts';

function makePortFor(editor: Editor) {
    return { port: new EditorPort(editor, (d) => editor.handleInput(d)) };
}
