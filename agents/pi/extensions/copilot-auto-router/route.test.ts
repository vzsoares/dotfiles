import { describe, expect, test } from 'bun:test';

import register from './index.ts';
import {
    decide,
    emptyState,
    isModelNotSupported,
    levelOf,
    type ModelRef,
    parseRoutes,
    parseState,
    pick,
    rewriteDenied,
    rewriteForRouter,
} from './route.ts';

const routes = parseRoutes({
    low: ['github-copilot/haiku', 'github-copilot/flash'],
    high: ['github-copilot/sonnet', 'github-copilot/gpt'],
});

const model = (id: string, provider = 'github-copilot'): ModelRef => ({
    provider,
    id,
});
const registry = (...ms: ModelRef[]) => ({ getAvailable: () => ms });

describe('pick', () => {
    test('takes the first candidate of its level', () => {
        const r = pick(
            routes,
            'high',
            registry(model('sonnet'), model('haiku')),
        );
        expect(r.ok && r.model.id).toBe('sonnet');
        expect(r.skipped).toEqual([]);
    });

    test('skips an unavailable model and falls through, reporting it', () => {
        const r = pick(routes, 'low', registry(model('flash')));
        expect(r.ok && r.model.id).toBe('flash');
        expect(r.skipped).toEqual(['github-copilot/haiku']);
    });

    test('never picks a model outside the map, even if available', () => {
        const r = pick(
            routes,
            'low',
            registry(model('sonnet'), model('haiku', 'anthropic')),
        );
        expect(r.ok).toBe(false);
    });

    test('a missing login is a message, not a throw', () => {
        const r = pick(routes, 'high', registry());
        expect(r.ok).toBe(false);
        if (!r.ok) expect(r.message).toContain('/login github-copilot');
    });

    test('exclude skips the failed model on retry', () => {
        const r = pick(
            routes,
            'low',
            registry(model('haiku'), model('flash')),
            new Set(),
            new Set(['github-copilot/haiku']),
        );
        expect(r.ok && r.model.id).toBe('flash');
    });
});

describe('parseRoutes', () => {
    test('rejects a non-copilot model', () => {
        expect(() =>
            parseRoutes({ low: ['anthropic/x'], high: ['github-copilot/y'] }),
        ).toThrow('not a github-copilot');
    });
    test('rejects an empty or missing level', () => {
        expect(() =>
            parseRoutes({ low: [], high: ['github-copilot/y'] }),
        ).toThrow();
        expect(() => parseRoutes({ low: ['github-copilot/y'] })).toThrow();
        expect(() => parseRoutes(null)).toThrow();
    });
    test('rejects a bare provider prefix', () => {
        expect(() =>
            parseRoutes({
                low: ['github-copilot/'],
                high: ['github-copilot/y'],
            }),
        ).toThrow();
    });
});

test('levelOf maps high, everything else is low', () => {
    expect(levelOf('high')).toBe('high');
    expect(levelOf('low')).toBe('low');
    expect(levelOf('medium')).toBe('low');
});

describe('decide', () => {
    const reg = registry(model('haiku'), model('flash'), model('sonnet'));

    test('continuation keeps a usable previous model of the level', () => {
        const r = decide(
            routes,
            {
                reason: 'continuation',
                thinkingLevel: 'low',
                previous: model('flash'),
            },
            reg,
        );
        expect(r.ok && r.model.id).toBe('flash');
    });

    test('continuation re-picks when the level changed', () => {
        const r = decide(
            routes,
            {
                reason: 'continuation',
                thinkingLevel: 'high',
                previous: model('haiku'),
            },
            reg,
        );
        expect(r.ok && r.model.id).toBe('sonnet');
    });

    test('continuation re-picks when previous is unavailable or unmapped', () => {
        const gone = decide(
            routes,
            {
                reason: 'continuation',
                thinkingLevel: 'low',
                previous: model('flash'),
            },
            registry(model('haiku')),
        );
        expect(gone.ok && gone.model.id).toBe('haiku');
        const foreign = decide(
            routes,
            {
                reason: 'continuation',
                thinkingLevel: 'low',
                previous: model('haiku', 'anthropic'),
            },
            registry(model('haiku', 'anthropic'), model('flash')),
        );
        expect(foreign.ok && foreign.model.id).toBe('flash');
    });

    test('retry avoids the failed model without calling it unavailable', () => {
        const r = decide(
            routes,
            { reason: 'retry', thinkingLevel: 'low', failed: model('haiku') },
            reg,
        );
        expect(r.ok && r.model.id).toBe('flash');
        expect(r.ok && r.notices).toEqual([]);
    });

    test('nothing usable is a message', () => {
        const r = decide(
            routes,
            { reason: 'user', thinkingLevel: 'high' },
            registry(),
        );
        expect(r.ok).toBe(false);
    });
});

test('levelOf sends xhigh and max to high', () => {
    expect(levelOf('xhigh')).toBe('high');
    expect(levelOf('max')).toBe('high');
});

const PI_RETRYABLE = /provider.?returned.?(?:an.?)?error/i; // pi 1.11.0 RETRYABLE_PROVIDER_ERROR_PATTERN entry

const BAD =
    '400 {"error":{"code":"model_not_supported","message":"The requested model is not supported."}}';
const retryReq = (failed: ModelRef, level = 'high', err = BAD) => ({
    reason: 'retry',
    thinkingLevel: level,
    failed,
    failedError: err,
});
const full = registry(
    model('haiku'),
    model('flash'),
    model('sonnet'),
    model('gpt'),
);

describe('denial learning', () => {
    test('model_not_supported on retry denies the failed model and picks the next', () => {
        const r = decide(routes, retryReq(model('sonnet')), full);
        expect(r.ok && r.model.id).toBe('gpt');
        expect(r.state.denied).toEqual(['github-copilot/sonnet']);
        expect(r.ok && r.notices).toHaveLength(1);
    });

    test('another error excludes the failed model for that retry only', () => {
        const r = decide(
            routes,
            retryReq(model('sonnet'), 'high', '500 server error'),
            full,
        );
        expect(r.ok && r.model.id).toBe('gpt');
        expect(r.state.denied).toEqual([]);
        const later = decide(
            routes,
            { reason: 'user', thinkingLevel: 'high' },
            full,
            r.state,
        );
        expect(later.ok && later.model.id).toBe('sonnet');
    });

    test('denied ids stay excluded on later user and continuation requests', () => {
        const state = decide(routes, retryReq(model('sonnet')), full).state;
        const user = decide(
            routes,
            { reason: 'user', thinkingLevel: 'high' },
            full,
            state,
        );
        expect(user.ok && user.model.id).toBe('gpt');
        const cont = decide(
            routes,
            {
                reason: 'continuation',
                thinkingLevel: 'high',
                previous: model('sonnet'),
            },
            full,
            state,
        );
        expect(cont.ok && cont.model.id).toBe('gpt');
    });

    test('denial accumulates across the high list and ends in low, warning once', () => {
        const s1 = decide(routes, retryReq(model('sonnet')), full).state;
        const r2 = decide(routes, retryReq(model('gpt')), full, s1);
        expect(r2.ok && r2.model.id).toBe('haiku');
        expect(
            r2.ok && r2.notices.some((n) => n.includes('downgraded to low')),
        ).toBe(true);
        expect(r2.state.downgraded).toBe(true);
        const next = decide(
            routes,
            { reason: 'user', thinkingLevel: 'high' },
            full,
            r2.state,
        );
        expect(next.ok && next.model.id).toBe('haiku');
        expect(next.ok && next.notices).toEqual([]);
    });

    test('low exhausted ends in a combined error, not a loop', () => {
        const state = {
            denied: ['github-copilot/haiku', 'github-copilot/flash'],
            noticed: [],
            downgraded: true,
        };
        const r = decide(
            routes,
            { reason: 'user', thinkingLevel: 'low' },
            registry(model('haiku'), model('flash')),
            state,
        );
        expect(r.ok).toBe(false);
        if (!r.ok) {
            expect(r.message).toContain(
                'denied: github-copilot/haiku, github-copilot/flash',
            );
            expect(r.message).toContain('unavailable: none');
            expect(r.message).toContain('routes.json');
        }
        const high = decide(
            routes,
            { reason: 'user', thinkingLevel: 'high' },
            registry(model('haiku')),
            state,
        );
        expect(high.ok).toBe(false);
    });

    test('a retry budget shorter than the list leaves state for the next turn', () => {
        const s1 = decide(routes, retryReq(model('sonnet')), full).state;
        const next = decide(
            routes,
            { reason: 'user', thinkingLevel: 'high' },
            full,
            s1,
        );
        expect(next.ok && next.model.id).toBe('gpt');
    });

    test('skipped notice shows once per level', () => {
        const reg = registry(model('flash'));
        const first = decide(
            routes,
            { reason: 'user', thinkingLevel: 'low' },
            reg,
        );
        expect(first.ok && first.notices).toHaveLength(1);
        const second = decide(
            routes,
            { reason: 'user', thinkingLevel: 'low' },
            reg,
            first.state,
        );
        expect(second.ok && second.notices).toEqual([]);
    });

    test('state round-trips through JSON and tolerates junk', () => {
        const state = decide(routes, retryReq(model('sonnet')), full).state;
        expect(parseState(JSON.parse(JSON.stringify(state)))).toEqual(state);
        expect(parseState(null)).toEqual(emptyState());
        expect(parseState({ denied: [1, 'a'], noticed: ['x', 'low'] })).toEqual(
            {
                denied: ['a'],
                noticed: ['low'],
                downgraded: false,
            },
        );
    });
});

describe('rewriteDenied', () => {
    const msg = (over: Record<string, string> = {}) => ({
        role: 'assistant',
        provider: 'github-copilot',
        stopReason: 'error',
        errorMessage: BAD,
        ...over,
    });

    test('matching text becomes retryable and keeps the original', () => {
        const out = rewriteDenied(msg());
        expect(out.role).toBe('assistant');
        expect(PI_RETRYABLE.test(out.errorMessage)).toBe(true);
        expect(out.errorMessage).toContain(BAD);
        expect(out.errorMessage).toContain('try again');
    });

    test('is applied once per message', () => {
        const once = rewriteDenied(msg());
        expect(rewriteDenied(once)).toBe(once);
    });

    test('everything else passes through identical', () => {
        for (const m of [
            msg({ errorMessage: '400 context length exceeded' }),
            msg({ provider: 'anthropic' }),
            msg({ stopReason: 'stop' }),
            msg({ role: 'user' }),
        ]) {
            expect(rewriteDenied(m)).toBe(m);
        }
    });

    test('detects both spellings', () => {
        expect(
            isModelNotSupported('The requested model is not supported'),
        ).toBe(true);
        expect(isModelNotSupported(undefined)).toBe(false);
    });
});

describe('rewriteForRouter', () => {
    const bad = {
        role: 'assistant',
        provider: 'github-copilot',
        stopReason: 'error',
        errorMessage: BAD,
    };
    test('rewrites while the router model is selected', () => {
        const out = rewriteForRouter(model('copilot-auto', 'router'), bad);
        expect(PI_RETRYABLE.test(out.errorMessage)).toBe(true);
    });
    test('leaves a manual Copilot selection or no selection untouched', () => {
        expect(rewriteForRouter(model('sonnet'), bad)).toBe(bad);
        expect(rewriteForRouter(undefined, bad)).toBe(bad);
        expect(rewriteForRouter(model('other', 'router'), bad)).toBe(bad);
    });
});

describe('transient errors', () => {
    test('a 500 on the last undenied high model does not downgrade', () => {
        const only = registry(model('sonnet'), model('haiku'));
        const state = {
            denied: ['github-copilot/gpt'],
            noticed: [],
            downgraded: false,
        };
        const r = decide(
            routes,
            retryReq(model('sonnet'), 'high', '500 server error'),
            only,
            state,
        );
        expect(r.ok && r.model.id).toBe('sonnet');
        expect(r.state.downgraded).toBe(false);
    });

    test('a no-op request keeps the state unchanged', () => {
        const r = decide(
            routes,
            { reason: 'user', thinkingLevel: 'high' },
            full,
        );
        expect(r.state).toEqual(emptyState());
    });
});

describe('registration', () => {
    test('registers router/copilot-auto and no plain auto, and wires the rewrite', () => {
        const ids: string[] = [];
        const names: string[] = [];
        let onEnd: unknown;
        register({
            registerVirtualModel: (m) => {
                ids.push(`${m.provider}/${m.id}`);
                names.push(m.name);
            },
            on: (event, handler) => {
                if (event === 'message_end') onEnd = handler;
                return () => {};
            },
        });
        expect(ids).toEqual(['router/copilot-auto']);
        expect(names).toEqual(['Copilot Auto']);
        expect(typeof onEnd).toBe('function');
    });
});
