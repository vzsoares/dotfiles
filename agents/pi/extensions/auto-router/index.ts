import { readFileSync } from 'node:fs';
import type { ExtensionAPI } from '@earendil-works/pi-coding-agent';

import { decide, parseRoutes } from './route.ts';

const routes = parseRoutes(
    JSON.parse(readFileSync(new URL('./routes.json', import.meta.url), 'utf8')),
);

export default function (pi: ExtensionAPI) {
    pi.registerVirtualModel({
        provider: 'router',
        id: 'auto',
        name: 'Auto',
        thinkingLevels: ['low', 'high'],
        route(request, ctx) {
            const result = decide(
                routes,
                {
                    reason: request.reason,
                    thinkingLevel: request.thinkingLevel,
                    previous: request.previous?.model,
                    failed: request.failed?.model,
                },
                ctx.modelRegistry,
            );
            if (!result.ok) throw new Error(result.message);
            if (result.skipped.length > 0) {
                ctx.ui.notify(
                    `auto: skipped ${result.skipped.join(', ')}; using ${result.model.provider}/${result.model.id}`,
                    'warning',
                );
            }
            return {
                model: result.model,
                thinkingLevel:
                    request.reason === 'continuation' && request.previous
                        ? (request.previous.thinkingLevel ??
                          request.thinkingLevel)
                        : request.thinkingLevel,
            };
        },
    });
}
