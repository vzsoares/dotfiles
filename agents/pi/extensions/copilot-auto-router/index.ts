import { readFileSync } from 'node:fs';
import type { ExtensionAPI } from '@earendil-works/pi-coding-agent';

import type { RouterState } from './route.ts';
import {
    decide,
    parseRoutes,
    parseState,
    ROUTER_ID,
    ROUTER_PROVIDER,
    rewriteForRouter,
} from './route.ts';

const routes = parseRoutes(
    JSON.parse(readFileSync(new URL('./routes.json', import.meta.url), 'utf8')),
);

// Direct requests carry no router state and a throwing route() cannot return any; this keeps denials for them.
let learned: string[] = [];

export default function (
    pi: Pick<ExtensionAPI, 'registerVirtualModel' | 'on'>,
) {
    pi.on('session_start', () => {
        learned = [];
    });

    pi.registerVirtualModel<RouterState>({
        provider: ROUTER_PROVIDER,
        id: ROUTER_ID,
        name: 'Copilot Auto',
        thinkingLevels: ['low', 'high'],
        route(request, ctx) {
            const stored = parseState(request.state);
            const prior = {
                ...stored,
                denied: [...new Set([...stored.denied, ...learned])],
            };
            const result = decide(
                routes,
                {
                    reason: request.reason,
                    thinkingLevel: request.thinkingLevel,
                    previous: request.previous?.model,
                    failed: request.failed?.model,
                    failedError: request.failed?.message.errorMessage,
                },
                ctx.modelRegistry,
                prior,
            );
            learned = result.state.denied;
            if (!result.ok) throw new Error(result.message);
            for (const notice of result.notices) {
                ctx.ui.notify(notice, 'warning');
            }
            const changed =
                JSON.stringify(result.state) !== JSON.stringify(stored);
            return {
                model: result.model,
                thinkingLevel:
                    request.reason === 'continuation' && request.previous
                        ? (request.previous.thinkingLevel ??
                          request.thinkingLevel)
                        : request.thinkingLevel,
                state: changed ? result.state : undefined,
            };
        },
    });

    pi.on('message_end', (event, ctx) => {
        const message = rewriteForRouter(ctx.model, event.message);
        return message === event.message ? undefined : { message };
    });
}
