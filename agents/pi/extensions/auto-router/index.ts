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

export default function (pi: ExtensionAPI) {
    pi.registerVirtualModel<RouterState>({
        provider: ROUTER_PROVIDER,
        id: ROUTER_ID,
        name: 'Auto',
        thinkingLevels: ['low', 'high'],
        route(request, ctx) {
            const prior = parseState(request.state);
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
            if (!result.ok) throw new Error(result.message);
            for (const notice of result.notices) {
                ctx.ui.notify(notice, 'warning');
            }
            const changed =
                JSON.stringify(result.state) !== JSON.stringify(prior);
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
