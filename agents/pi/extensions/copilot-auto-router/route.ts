export type Level = 'low' | 'high';

export type Routes = Record<Level, readonly string[]>;

export interface ModelRef {
    provider: string;
    id: string;
}

export type Pick<M extends ModelRef> =
    | { ok: true; model: M; skipped: string[] }
    | { ok: false; message: string; skipped: string[] };

/** JSON-serializable; stored by pi on the session branch. */
export interface RouterState {
    denied: string[];
    noticed: Level[];
    downgraded: boolean;
}

export const emptyState = (): RouterState => ({
    denied: [],
    noticed: [],
    downgraded: false,
});

export function parseState(raw: unknown): RouterState {
    if (typeof raw !== 'object' || raw === null) return emptyState();
    const denied = 'denied' in raw ? raw.denied : undefined;
    const noticed = 'noticed' in raw ? raw.noticed : undefined;
    return {
        denied: Array.isArray(denied)
            ? denied.filter((d): d is string => typeof d === 'string')
            : [],
        noticed: Array.isArray(noticed)
            ? noticed.filter((n): n is Level => n === 'low' || n === 'high')
            : [],
        downgraded: 'downgraded' in raw && raw.downgraded === true,
    };
}

const NOT_SUPPORTED = /model_not_supported|requested model is not supported/i;

export const isModelNotSupported = (text: string | undefined): boolean =>
    text !== undefined && NOT_SUPPORTED.test(text);

const RETRY_PREFIX = 'Provider returned error: ';
const RETRY_SUFFIX =
    ' (denied models are skipped; if this persists, try again)';

interface MessageLike {
    role: string;
    provider?: string;
    stopReason?: string;
    errorMessage?: string;
}

export const isRouterModel = (m: ModelRef | undefined): boolean =>
    m?.provider === ROUTER_PROVIDER && m.id === ROUTER_ID;

/** Rewrites only while the router virtual model is selected; a manual Copilot selection is untouched. */
export function rewriteForRouter<M extends MessageLike>(
    selected: ModelRef | undefined,
    message: M,
): M {
    return isRouterModel(selected) ? rewriteDenied(message) : message;
}

/** Makes a Copilot model_not_supported error match pi's retryable pattern ("provider returned error"). */
export function rewriteDenied<M extends MessageLike>(message: M): M {
    const text = message.errorMessage;
    if (
        message.role !== 'assistant' ||
        message.provider !== ALLOWED_PROVIDER ||
        message.stopReason !== 'error' ||
        !isModelNotSupported(text) ||
        text?.startsWith(RETRY_PREFIX)
    ) {
        return message;
    }
    return { ...message, errorMessage: RETRY_PREFIX + text + RETRY_SUFFIX };
}

const ALLOWED_PROVIDER = 'github-copilot';
export const ROUTER_PROVIDER = 'router';
export const ROUTER_ID = 'copilot-auto';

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

/** First candidate of `level` that is neither denied nor excluded and that the registry reports as usable. */
export function pick<M extends ModelRef>(
    routes: Routes,
    level: Level,
    registry: { getAvailable(): readonly M[] },
    denied: ReadonlySet<string> = new Set(),
    exclude: ReadonlySet<string> = new Set(),
): Pick<M> {
    const available = registry.getAvailable();
    const skipped: string[] = [];
    for (const ref of routes[level]) {
        if (denied.has(ref) || exclude.has(ref)) continue;
        const found = available.find((m) => `${m.provider}/${m.id}` === ref);
        if (found) return { ok: true, model: found, skipped };
        skipped.push(ref);
    }
    const deniedHere = routes[level].filter((ref) => denied.has(ref));
    return {
        ok: false,
        skipped,
        message: `copilot-auto: no usable ${level} model (denied: ${deniedHere.join(', ') || 'none'}; unavailable: ${skipped.join(', ') || 'none'}); check routes.json and /login ${ALLOWED_PROVIDER}`,
    };
}

export interface Request<M extends ModelRef> {
    reason: string;
    thinkingLevel: string;
    previous?: M;
    failed?: ModelRef;
    failedError?: string;
}

export type Decision<M extends ModelRef> =
    | { ok: true; model: M; notices: string[]; state: RouterState }
    | { ok: false; message: string; state: RouterState };

const refOf = (m: ModelRef) => `${m.provider}/${m.id}`;

/**
 * Continuations keep a usable, undenied previous model of the level. A model_not_supported
 * retry denies the failed model for the rest of the session. An exhausted high list
 * downgrades to low, never the reverse.
 */
export function decide<M extends ModelRef>(
    routes: Routes,
    request: Request<M>,
    registry: { getAvailable(): readonly M[] },
    state: RouterState = emptyState(),
): Decision<M> {
    const level = levelOf(request.thinkingLevel);
    const denied = new Set(state.denied);
    const notices: string[] = [];
    const failedRef =
        request.reason === 'retry' && request.failed
            ? refOf(request.failed)
            : undefined;
    const exclude = new Set<string>();
    let newlyDenied: string | undefined;
    if (failedRef) {
        exclude.add(failedRef);
        if (
            isModelNotSupported(request.failedError) &&
            !denied.has(failedRef)
        ) {
            denied.add(failedRef);
            newlyDenied = failedRef;
        }
    }
    const next: RouterState = {
        denied: [...denied],
        noticed: [...state.noticed],
        downgraded: state.downgraded,
    };
    const prev = request.previous;
    if (request.reason === 'continuation' && prev) {
        const ref = refOf(prev);
        const usable = registry.getAvailable().some((m) => refOf(m) === ref);
        if (usable && routes[level].includes(ref) && !denied.has(ref)) {
            return { ok: true, model: prev, notices, state: next };
        }
    }

    let used: Level = level;
    let result = pick(routes, level, registry, denied, exclude);
    if (!result.ok && exclude.size > 0) {
        result = pick(routes, level, registry, denied);
    }
    if (!result.ok && level === 'high') {
        const low = pick(routes, 'low', registry, denied, exclude);
        if (low.ok) {
            used = 'low';
            result = low;
            if (!next.downgraded) {
                next.downgraded = true;
                notices.push(
                    `copilot-auto: every high model is denied or unavailable; downgraded to low (${refOf(low.model)})`,
                );
            }
        } else {
            result = low;
        }
    }
    if (!result.ok) return { ok: false, message: result.message, state: next };
    if (newlyDenied) {
        notices.push(
            `copilot-auto: ${newlyDenied} is not supported by Copilot; using ${refOf(result.model)}`,
        );
    }
    if (result.skipped.length > 0 && !next.noticed.includes(used)) {
        next.noticed.push(used);
        notices.push(
            `copilot-auto: skipped ${result.skipped.join(', ')}; using ${refOf(result.model)}`,
        );
    }
    return { ok: true, model: result.model, notices, state: next };
}
