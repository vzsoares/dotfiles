export type Level = 'low' | 'high';

export type Routes = Record<Level, readonly string[]>;

export interface ModelRef {
    provider: string;
    id: string;
}

export type Pick<M extends ModelRef> =
    | { ok: true; model: M; skipped: string[] }
    | { ok: false; message: string; skipped: string[] };

const ALLOWED_PROVIDER = 'github-copilot';

export function parseRoutes(raw: unknown): Routes {
    const low = list(raw, 'low');
    const high = list(raw, 'high');
    return { low, high };
}

function list(raw: unknown, level: Level): string[] {
    const value =
        typeof raw === 'object' && raw !== null && level in raw
            ? Object.entries(raw).find(([k]) => k === level)?.[1]
            : undefined;
    if (!Array.isArray(value) || value.length === 0) {
        throw new Error(`routes.json: "${level}" must be a non-empty list`);
    }
    return value.map((entry) => {
        if (
            typeof entry !== 'string' ||
            !entry.startsWith(`${ALLOWED_PROVIDER}/`) ||
            entry.length === ALLOWED_PROVIDER.length + 1
        ) {
            throw new Error(
                `routes.json: "${String(entry)}" is not a ${ALLOWED_PROVIDER}/<id> model`,
            );
        }
        return entry;
    });
}

export function levelOf(thinkingLevel: string): Level {
    return thinkingLevel === 'high' ||
        thinkingLevel === 'xhigh' ||
        thinkingLevel === 'max'
        ? 'high'
        : 'low';
}

/** First candidate of `level` that the registry reports as usable, in map order. */
export function pick<M extends ModelRef>(
    routes: Routes,
    level: Level,
    registry: { getAvailable(): readonly M[] },
    exclude: ReadonlySet<string> = new Set(),
): Pick<M> {
    const available = registry.getAvailable();
    const skipped: string[] = [];
    for (const ref of routes[level]) {
        if (exclude.has(ref)) continue;
        const found = available.find((m) => `${m.provider}/${m.id}` === ref);
        if (found) return { ok: true, model: found, skipped };
        skipped.push(ref);
    }
    return {
        ok: false,
        skipped,
        message: `auto: no usable ${level} model (unavailable: ${skipped.join(', ') || 'none'}); check /login ${ALLOWED_PROVIDER}`,
    };
}

export interface Request<M extends ModelRef> {
    reason: string;
    thinkingLevel: string;
    previous?: M;
    failed?: ModelRef;
}

/** Continuations stay on the previous model while it is mapped for the level and usable. */
export function decide<M extends ModelRef>(
    routes: Routes,
    request: Request<M>,
    registry: { getAvailable(): readonly M[] },
): Pick<M> {
    const level = levelOf(request.thinkingLevel);
    const prev = request.previous;
    if (request.reason === 'continuation' && prev) {
        const ref = `${prev.provider}/${prev.id}`;
        const usable = registry
            .getAvailable()
            .some((m) => `${m.provider}/${m.id}` === ref);
        if (usable && routes[level].includes(ref)) {
            return { ok: true, model: prev, skipped: [] };
        }
    }
    const failed = request.failed;
    const exclude = new Set(
        request.reason === 'retry' && failed
            ? [`${failed.provider}/${failed.id}`]
            : [],
    );
    return pick(routes, level, registry, exclude);
}
