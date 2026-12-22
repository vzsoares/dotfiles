import { describe, expect, test } from 'bun:test';

import { decide, levelOf, type ModelRef, parseRoutes, pick } from './route.ts';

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
        expect(r.skipped).toEqual([]);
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
