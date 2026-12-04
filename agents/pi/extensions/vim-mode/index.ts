import type { ExtensionAPI } from '@earendil-works/pi-coding-agent';

import { VimEditor } from './vim-editor.ts';

export default function (pi: ExtensionAPI) {
    let enabled = process.env.PI_VIM !== '0';

    pi.on('session_start', (_event, ctx) => {
        if (ctx.mode !== 'tui' || !enabled) return;
        ctx.ui.setEditorComponent(
            (tui, theme, keybindings) => new VimEditor(tui, theme, keybindings),
        );
    });

    pi.registerCommand('vim', {
        description: 'Toggle vim keybindings in the prompt editor',
        handler: async (_args, ctx) => {
            if (ctx.mode !== 'tui') return;
            enabled = !enabled;
            ctx.ui.setEditorComponent(
                enabled
                    ? (tui, theme, keybindings) =>
                          new VimEditor(tui, theme, keybindings)
                    : undefined,
            );
            ctx.ui.notify(`vim mode ${enabled ? 'on' : 'off'}`, 'info');
        },
    });
}
