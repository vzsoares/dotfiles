/**
 * Everything on 127.0.0.1 with a temporary HOME: no launchd, no outside call.
 * Run with: bun test ./zen-relay/
 */
import { afterEach, describe, expect, test } from 'bun:test';
import {
    chmodSync,
    existsSync,
    mkdirSync,
    mkdtempSync,
    readdirSync,
    readFileSync,
    rmSync,
    statSync,
    writeFileSync,
} from 'node:fs';
import { createServer as createHttps } from 'node:https';
import {
    type AddressInfo,
    connect,
    createServer,
    type Server,
    Socket,
} from 'node:net';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';

import {
    appStore,
    caffeinate,
    crowded,
    isHostName,
    isPublicAddress,
    lastResults,
    listenAddress,
    MAX_APP_TUNNELS,
    MAX_SILENT,
    MAX_TUNNEL_LINES,
    MAX_TUNNELS,
    parseApps,
    paths,
    peerAllowed,
    type RelayOptions,
    serve,
    startRelay,
    upstreamAt,
    waitForAddress,
    watchAddress,
} from './relay';

const PUBLIC = '93.184.216.34';
const HOST_A = 'api.alpha.example';
const HOST_B = 'api.beta.example';
const SECRET_A = 'a'.repeat(64);
const SECRET_B = 'b'.repeat(64);
const RELAY = join(import.meta.dir, 'relay.ts');

const cleanups: (() => unknown)[] = [];
afterEach(async () => {
    for (const cleanup of cleanups.splice(0).reverse()) await cleanup();
});
const defer = (cleanup: () => unknown) => void cleanups.push(cleanup);

function portOf(address: AddressInfo | string | null): number {
    if (!address || typeof address === 'string')
        throw new Error('not listening');
    return address.port;
}

async function listening(server: Server): Promise<number> {
    if (!server.listening)
        await new Promise<void>((r) => server.once('listening', () => r()));
    return portOf(server.address());
}

async function until(done: () => boolean, ms = 2_000) {
    const end = Date.now() + ms;
    while (!done()) {
        if (Date.now() > end) throw new Error('timed out');
        await Bun.sleep(5);
    }
}

function tempHome(): string {
    const home = mkdtempSync(join(tmpdir(), 'zen-relay-'));
    defer(() => rmSync(home, { recursive: true, force: true }));
    return home;
}

function putApps(home: string, apps: unknown, mode = 0o600) {
    const at = paths(home);
    mkdirSync(at.secrets, { recursive: true, mode: 0o700 });
    writeFileSync(
        at.apps,
        typeof apps === 'string' ? apps : JSON.stringify({ apps }),
    );
    chmodSync(at.apps, mode);
}

function putSecret(home: string, app: string, secret: string, mode = 0o600) {
    const file = join(paths(home).secrets, app);
    writeFileSync(file, `${secret}\n`);
    chmodSync(file, mode);
}

/** Echoes what it gets, like a payer that answers. */
async function echo() {
    const open: Socket[] = [];
    const server = createServer((s) => {
        open.push(s);
        s.on('error', () => {});
        s.on('data', (d) => s.write(d));
    }).listen(0, '127.0.0.1');
    defer(() => {
        for (const s of open) s.destroy();
        server.close();
    });
    return { port: await listening(server) };
}

/** A relay with apps alpha and beta, its names resolving to what `dns` says. */
async function start(options: Partial<RelayOptions> = {}) {
    const home = tempHome();
    putApps(home, { alpha: { hosts: [HOST_A] }, beta: { hosts: [HOST_B] } });
    putSecret(home, 'alpha', SECRET_A);
    putSecret(home, 'beta', SECRET_B);
    const lines: string[] = [];
    const dialled: string[] = [];
    const resolved: string[] = [];
    const awake = { held: 0, taken: 0 };
    const dns: Record<string, string[]> = {
        [HOST_A]: [PUBLIC],
        [HOST_B]: [PUBLIC],
    };
    const target = await echo();
    const server = startRelay({
        host: '127.0.0.1',
        port: 0,
        apps: appStore(paths(home), (l) => lines.push(l)),
        log: (l) => lines.push(l),
        resolve: async (host) => {
            resolved.push(host);
            return dns[host] ?? [];
        },
        dial: (address) => {
            dialled.push(address);
            return connect(target.port, '127.0.0.1');
        },
        interfaces: () => ({}),
        keepAwake: () => {
            awake.held += 1;
            awake.taken += 1;
            return () => {
                awake.held -= 1;
            };
        },
        ...options,
    });
    const port = await listening(server);
    defer(() => server.close());
    return { home, lines, dialled, resolved, awake, dns, port, server };
}

const basic = (user: string, secret: string) =>
    `Basic ${Buffer.from(`${user}:${secret}`).toString('base64')}`;

const head = (
    user: string,
    secret: string,
    target: string,
    method = 'CONNECT',
) =>
    `${method} ${target} HTTP/1.1\r\nHost: ${target}\r\nProxy-Authorization: ${basic(user, secret)}\r\n\r\n`;

/** Sends a request and waits for the answer's head, or the line being cut. */
function send(port: number, request: string) {
    const socket = connect(port, '127.0.0.1');
    defer(() => socket.destroy());
    let got = '';
    socket.on('error', () => {});
    socket.on('data', (d) => {
        got += d.toString('latin1');
    });
    socket.write(request);
    const answer = new Promise<string>((resolve) => {
        socket.on('close', () => resolve(got));
        socket.on('data', () => {
            if (got.startsWith('HTTP/1.1 200') && got.includes('\r\n\r\n'))
                resolve(got);
        });
    });
    return { socket, answer, got: () => got };
}

const status = async (
    port: number,
    user: string,
    secret: string,
    target: string,
) => (await send(port, head(user, secret, target)).answer).split(' ')[1];

/** An open tunnel that has proved it carries bytes. */
async function tunnel(
    port: number,
    user = 'alpha',
    secret = SECRET_A,
    host = HOST_A,
) {
    const call = send(port, head(user, secret, `${host}:443`));
    expect(await call.answer).toStartWith('HTTP/1.1 200');
    const carries = async (text: string) => {
        call.socket.write(
            Buffer.concat([Buffer.from([0x16, 0x03]), Buffer.from(text)]),
        );
        await until(() => call.got().includes(text));
    };
    await carries('hello');
    return { ...call, carries };
}

function certificate(name: string) {
    const dir = mkdtempSync(join(tmpdir(), 'zen-relay-cert-'));
    const out = Bun.spawnSync([
        'openssl',
        'req',
        '-x509',
        '-newkey',
        'rsa:2048',
        '-nodes',
        '-days',
        '2',
        '-keyout',
        join(dir, 'key.pem'),
        '-out',
        join(dir, 'cert.pem'),
        '-subj',
        `/CN=${name}`,
        '-addext',
        `subjectAltName=DNS:${name}`,
    ]);
    if (!out.success) throw new Error(out.stderr.toString());
    const pem = {
        cert: readFileSync(join(dir, 'cert.pem'), 'utf8'),
        key: readFileSync(join(dir, 'key.pem'), 'utf8'),
    };
    rmSync(dir, { recursive: true });
    return pem;
}

test('a fetch through the relay arrives, and the relay only sees sealed bytes', async () => {
    const pem = certificate(HOST_A);
    const received: string[] = [];
    const server = createHttps(pem, (req, res) => {
        let body = '';
        req.on('data', (c) => {
            body += c;
        });
        req.on('end', () => {
            received.push(body);
            res.end('ok');
        });
    });
    await new Promise<void>((r) => server.listen(0, '127.0.0.1', r));
    defer(() => {
        server.closeAllConnections();
        server.close();
    });
    const wire: Buffer[] = [];
    const tap = createServer((from) => {
        const to = connect(portOf(server.address()), '127.0.0.1');
        for (const [a, b] of [
            [from, to],
            [to, from],
        ] as const) {
            a.on('data', (d: Buffer) => {
                wire.push(d);
                b.write(d);
            });
            a.on('error', () => b.destroy());
            a.on('close', () => b.end());
        }
    }).listen(0, '127.0.0.1');
    defer(() => tap.close());
    const tapPort = await listening(tap);
    const relay = await start({ dial: () => connect(tapPort, '127.0.0.1') });
    const answer = await fetch(`https://${HOST_A}/x`, {
        method: 'POST',
        body: 'Patient Made-Up',
        proxy: {
            url: `http://127.0.0.1:${relay.port}`,
            headers: { 'Proxy-Authorization': basic('alpha', SECRET_A) },
        },
        tls: { ca: pem.cert, rejectUnauthorized: true },
        keepalive: false,
    });
    expect(await answer.text()).toBe('ok');
    expect(received).toEqual(['Patient Made-Up']);
    const seen = Buffer.concat(wire).toString('latin1');
    expect(seen.length).toBeGreaterThan(1000);
    expect(seen).not.toContain('Patient Made-Up');
    await until(() => relay.lines.some((l) => l.includes(' tunnel ')));
    const log = relay.lines.join('\n');
    expect(log).toMatch(
        / app=alpha tunnel host=api\.alpha\.example up=\d+ down=\d+/,
    );
    expect(log).not.toContain(SECRET_A);
});

test('unknown app, wrong secret and no secret get the very same answer', async () => {
    const relay = await start();
    const answers = await Promise.all(
        [
            head('alpha', 'x'.repeat(64), `${HOST_A}:443`),
            head('intruder-name', SECRET_A, 'stranger.example:443'),
            head('alpha', SECRET_B, `${HOST_A}:443`),
            head('constructor', SECRET_A, `${HOST_A}:443`),
            `CONNECT ${HOST_A}:443 HTTP/1.1\r\n\r\n`,
            `GET http://stranger.example/ HTTP/1.1\r\nProxy-Authorization: Basic !!\r\n\r\n`,
        ].map((r) => send(relay.port, r).answer),
    );
    expect(new Set(answers).size).toBe(1);
    expect(answers[0]).toStartWith('HTTP/1.1 407 ');
    expect(answers[0]).not.toContain('Proxy-Authenticate');
    expect(relay.resolved).toEqual([]);
    expect(relay.dialled).toEqual([]);
    await until(() => relay.lines.length === 2);
    const log = relay.lines.join('\n');
    expect(log).toContain('app=alpha wrong_secret');
    expect(log).toContain('app=- wrong_secret');
    expect(log).not.toMatch(/intruder|stranger|constructor|alpha\.example/);
});

test('an app reaches only its own hosts, on 443, by CONNECT', async () => {
    const relay = await start();
    for (const target of [
        `${HOST_B}:443`,
        `${HOST_A}:80`,
        `${HOST_A}:8443`,
        HOST_A,
        `${HOST_A}.:443`,
        `x.${HOST_A}:443`,
        `${PUBLIC}:443`,
        'stranger.example:443',
    ])
        expect(await status(relay.port, 'alpha', SECRET_A, target)).toBe('403');
    const get = send(
        relay.port,
        head('alpha', SECRET_A, `${HOST_A}:443`, 'GET'),
    );
    expect(await get.answer).toStartWith('HTTP/1.1 403');
    expect(relay.resolved).toEqual([]);
    expect(
        await status(
            relay.port,
            'beta',
            SECRET_B,
            `${HOST_B.toUpperCase()}:443`,
        ),
    ).toBe('200');
    await until(() => relay.lines.length > 0);
    expect(relay.lines.join('\n')).not.toContain('stranger');
});

test('only public addresses count as public', () => {
    for (const address of [
        '0.0.0.0',
        '10.1.2.3',
        '100.64.0.1',
        '100.127.255.254',
        '127.0.0.1',
        '169.254.169.254',
        '172.16.0.1',
        '172.31.255.255',
        '192.168.0.1',
        '198.18.0.1',
        '224.0.0.1',
        '255.255.255.255',
        '::',
        '::1',
        'fe80::1',
        'fe80::1%en0',
        'fc00::1',
        'fd7a:115c:a1e0::1',
        'ff02::1',
        '::ffff:127.0.0.1',
        '::ffff:192.168.0.1',
        '::ffff:c0a8:1',
        '0:0:0:0:0:ffff:a00:1',
        '::ffff:93.184.216.34',
        '64:ff9b::a00:1',
        '2001::1',
        '2001:db8::1',
        '2002:c0a8:1::1',
        '2606:4700::1111%en0',
        'not-an-address',
        '127.1',
    ])
        expect({ address, public: isPublicAddress(address, {}) }).toEqual({
            address,
            public: false,
        });
    for (const address of [
        PUBLIC,
        '1.1.1.1',
        '100.128.0.1',
        '172.32.0.1',
        '2606:4700::1111',
    ])
        expect({ address, public: isPublicAddress(address, {}) }).toEqual({
            address,
            public: true,
        });
});

test("an address on this machine's own network is refused, public range or not", () => {
    const net = (address: string, family: 'IPv4' | 'IPv6', cidr: string) => ({
        address,
        family,
        cidr,
        netmask: '',
        mac: '',
        internal: false,
        scopeid: 0,
    });
    const lan = {
        en0: [
            net('2606:4700:10::5', 'IPv6', '2606:4700:10::5/64'),
            net('93.184.216.9', 'IPv4', '93.184.216.9/24'),
        ],
    };
    expect(isPublicAddress('2606:4700:10::99', lan)).toBe(false);
    expect(isPublicAddress(PUBLIC, lan)).toBe(false);
    // Another subnet of the delegated prefix, then another network altogether.
    expect(isPublicAddress('2606:4700:10:7::99', lan)).toBe(false);
    expect(isPublicAddress('2606:4700:11::99', lan)).toBe(true);
    expect(isPublicAddress('1.1.1.1', lan)).toBe(true);
});

test('a name that resolves to the home network is refused and never dialled', async () => {
    const relay = await start();
    for (const addresses of [
        ['192.168.0.10'],
        ['127.0.0.1'],
        ['100.101.102.103'],
        ['::1'],
        ['::ffff:10.0.0.1'],
        ['fd7a:115c:a1e0::2'],
        ['fe80::2'],
        [PUBLIC, '192.168.0.10'],
    ]) {
        relay.dns[HOST_A] = addresses;
        expect(
            await status(relay.port, 'alpha', SECRET_A, `${HOST_A}:443`),
        ).toBe('403');
    }
    relay.dns[HOST_A] = [];
    expect(await status(relay.port, 'alpha', SECRET_A, `${HOST_A}:443`)).toBe(
        '502',
    );
    expect(relay.dialled).toEqual([]);
    expect(relay.awake.taken).toBe(0);
    await until(() => relay.lines.some((l) => l.includes('private_address')));
});

test('the address dialled is the address checked, though DNS changes its answer', async () => {
    let asked = 0;
    const target = await echo();
    const dialled: string[] = [];
    const relay = await start({
        resolve: async () => (asked++ === 0 ? [PUBLIC] : ['192.168.0.10']),
        dial: (address) => {
            dialled.push(address);
            return connect(target.port, '127.0.0.1');
        },
    });
    await tunnel(relay.port);
    expect([asked, dialled]).toEqual([1, [PUBLIC]]);
    expect(await status(relay.port, 'alpha', SECRET_A, `${HOST_A}:443`)).toBe(
        '403',
    );
    expect(dialled).toEqual([PUBLIC]);
});

test("the system's own resolver is checked too", async () => {
    const relay = await start({
        resolve: undefined,
        apps: () =>
            new Map([
                [
                    'alpha',
                    {
                        hosts: new Set(['localhost']),
                        tunnelMinutes: 1,
                        secret: new Bun.CryptoHasher('sha256')
                            .update(SECRET_A)
                            .digest(),
                    },
                ],
            ]),
    });
    expect(await status(relay.port, 'alpha', SECRET_A, 'localhost:443')).toBe(
        '403',
    );
    expect(relay.dialled).toEqual([]);
});

test('an address that does not answer gives way to the next checked one', async () => {
    const target = await echo();
    const dialled: string[] = [];
    const dead = createServer().listen(0, '127.0.0.1');
    const deadPort = await listening(dead);
    await new Promise((r) => dead.close(r));
    const relay = await start({
        resolve: async () => ['1.1.1.1', PUBLIC],
        dial: (address) => {
            dialled.push(address);
            return connect(
                address === PUBLIC ? target.port : deadPort,
                '127.0.0.1',
            );
        },
    });
    await tunnel(relay.port);
    expect(dialled).toEqual(['1.1.1.1', PUBLIC]);
    expect(relay.awake.held).toBe(1);
});

test('a removed app or a changed secret is refused at once; open tunnels stay', async () => {
    const relay = await start();
    const alpha = await tunnel(relay.port);
    const beta = await tunnel(relay.port, 'beta', SECRET_B, HOST_B);
    putSecret(relay.home, 'alpha', 'n'.repeat(64));
    expect(await status(relay.port, 'alpha', SECRET_A, `${HOST_A}:443`)).toBe(
        '407',
    );
    expect(
        await status(relay.port, 'alpha', 'n'.repeat(64), `${HOST_A}:443`),
    ).toBe('200');
    putApps(relay.home, { alpha: { hosts: [HOST_A] } });
    expect(await status(relay.port, 'beta', SECRET_B, `${HOST_B}:443`)).toBe(
        '407',
    );
    await alpha.carries('still-alpha');
    await beta.carries('still-beta');
    putApps(relay.home, { alpha: { hosts: [HOST_B] } });
    expect(
        await status(relay.port, 'alpha', 'n'.repeat(64), `${HOST_A}:443`),
    ).toBe('403');
    rmSync(paths(relay.home).apps);
    expect(
        await status(relay.port, 'alpha', 'n'.repeat(64), `${HOST_B}:443`),
    ).toBe('407');
});

test('a broken apps.json keeps the last good one and says so once', async () => {
    const relay = await start();
    const ok = () => status(relay.port, 'alpha', SECRET_A, `${HOST_A}:443`);
    const said = () =>
        relay.lines.filter((l) => l.includes('config apps.json'));
    expect(await ok()).toBe('200');
    for (const broken of [
        '{',
        '{"apps":{"alpha":{"hosts":["*.example"]}}}',
        '',
    ]) {
        putApps(relay.home, broken);
        expect(await ok()).toBe('200');
        expect(await ok()).toBe('200');
    }
    expect(said().length).toBeLessThanOrEqual(3);
    putApps(relay.home, { alpha: { hosts: [HOST_A] } });
    await ok();
    putApps(relay.home, '{');
    const before = said().length;
    await ok();
    await ok();
    expect(said().length).toBe(before + 1);
    // Secrets are still read while the file is broken.
    rmSync(join(paths(relay.home).secrets, 'alpha'));
    expect(await ok()).toBe('407');
});

test('a file others can read, or no file, refuses', async () => {
    const relay = await start();
    const ok = () => status(relay.port, 'alpha', SECRET_A, `${HOST_A}:443`);
    putSecret(relay.home, 'alpha', SECRET_A, 0o644);
    expect(await ok()).toBe('407');
    putSecret(relay.home, 'alpha', SECRET_A);
    chmodSync(paths(relay.home).secrets, 0o755);
    expect(await ok()).toBe('407');
    chmodSync(paths(relay.home).secrets, 0o700);
    putSecret(relay.home, 'alpha', 'short');
    expect(await status(relay.port, 'alpha', 'short', `${HOST_A}:443`)).toBe(
        '407',
    );

    const fresh = await start();
    putApps(fresh.home, { alpha: { hosts: [HOST_A] } }, 0o644);
    expect(await status(fresh.port, 'alpha', SECRET_A, `${HOST_A}:443`)).toBe(
        '407',
    );
    const none = tempHome();
    expect(appStore(paths(none), () => {})().size).toBe(0);
});

test('apps.json takes exact names and sane times only', () => {
    const bad = (apps: unknown) => () => parseApps(JSON.stringify({ apps }));
    for (const host of [
        '*',
        '*.example.com',
        '.example.com',
        'example.com.',
        'localhost',
        '127.0.0.1',
        '127.1',
        '0x7f.0.0.1',
        '1.2.3.0x4',
        '::1',
        '[::1]',
        'example.com:443',
        'https://example.com',
        'a b.com',
        'Example.com',
        '',
    ]) {
        expect({ host, ok: isHostName(host) }).toEqual({ host, ok: false });
        expect(bad({ x: { hosts: [host] } })).toThrow();
    }
    expect(bad({ 'a:b': { hosts: [] } })).toThrow();
    expect(bad({ '../x': { hosts: [] } })).toThrow();
    expect(bad({ __proto: { hosts: [] } })).toThrow();
    for (const tunnelMinutes of [0, -1, 31, '3', null])
        expect(bad({ x: { hosts: [HOST_A], tunnelMinutes } })).toThrow();
    expect(bad({ x: { hosts: [HOST_A], tunelMinutes: 5 } })).toThrow();
    expect(() => parseApps('{"apps":{},"allow":1}')).toThrow();
    expect(
        parseApps(JSON.stringify({ apps: { x: { hosts: [HOST_A] } } })).get(
            'x',
        ),
    ).toEqual({
        hosts: [HOST_A],
        tunnelMinutes: 3,
    });
});

test('one app cannot starve another, and all together have a ceiling', async () => {
    const relay = await start();
    for (let i = 0; i < MAX_APP_TUNNELS; i++) await tunnel(relay.port);
    expect(await status(relay.port, 'alpha', SECRET_A, `${HOST_A}:443`)).toBe(
        '503',
    );
    const beta = await tunnel(relay.port, 'beta', SECRET_B, HOST_B);
    beta.socket.destroy();

    const many = Object.fromEntries(
        ['alpha', 'beta', 'gamma'].map((n) => [n, { hosts: [HOST_A] }]),
    );
    putApps(relay.home, many);
    putSecret(relay.home, 'gamma', SECRET_B);
    await until(() => relay.awake.held === 1);
    for (let i = MAX_APP_TUNNELS; i < MAX_TUNNELS; i++) {
        const app = i < 2 * MAX_APP_TUNNELS ? 'beta' : 'gamma';
        await tunnel(relay.port, app, SECRET_B, HOST_A);
    }
    expect(await status(relay.port, 'gamma', SECRET_B, `${HOST_A}:443`)).toBe(
        '503',
    );
});

test('connections without a secret never crowd out an app', async () => {
    const relay = await start();
    const silent = Array.from({ length: 40 }, () =>
        connect(relay.port, '127.0.0.1').on('error', () => {}),
    );
    defer(() => {
        for (const s of silent) s.destroy();
    });
    await Bun.sleep(100);
    expect(silent.filter((s) => !s.destroyed).length).toBeLessThanOrEqual(
        MAX_SILENT,
    );
    await tunnel(relay.port);
});

test('unsealed traffic and an endless header are cut', async () => {
    const relay = await start();
    const call = send(relay.port, head('alpha', SECRET_A, `${HOST_A}:443`));
    await call.answer;
    call.socket.write('GET / HTTP/1.1\r\n\r\n');
    await until(() => relay.lines.some((l) => l.includes('not_tls')));
    expect(call.got()).not.toContain('GET /');
    const long = send(
        relay.port,
        `CONNECT a:443 HTTP/1.1\r\nX: ${'x'.repeat(20_000)}`,
    );
    expect(await long.answer).toContain('431');
});

test("a tunnel ends at its app's time, and the Mac is let go", async () => {
    const relay = await start({ minuteMs: 100 });
    putApps(relay.home, { alpha: { hosts: [HOST_A], tunnelMinutes: 3 } });
    const call = await tunnel(relay.port);
    const trickle = setInterval(() => call.socket.write('x'), 20);
    defer(() => clearInterval(trickle));
    expect(relay.awake.held).toBe(1);
    await Bun.sleep(150);
    expect(call.socket.destroyed).toBe(false);
    await until(() => call.socket.destroyed || call.socket.readableEnded);
    await until(() => relay.awake.held === 0);
});

test('the same failure over and over writes one line', async () => {
    const relay = await start();
    for (let i = 0; i < 10; i++)
        await status(relay.port, 'alpha', 'z'.repeat(64), `${HOST_A}:443`);
    await Bun.sleep(50);
    expect(relay.lines).toHaveLength(1);
});

test('it listens on the Tailscale address only, and takes callers from there', () => {
    const net = (address: string) => ({
        address,
        family: 'IPv4' as const,
        netmask: '',
        mac: '',
        internal: false,
        cidr: null,
    });
    const interfaces = {
        en0: [net('192.168.0.10')],
        wan0: [net('100.64.9.9')],
        utun4: [net('100.101.102.103')],
    };
    expect(listenAddress(undefined, interfaces)).toBe('100.101.102.103');
    for (const bad of ['0.0.0.0', '192.168.0.10', '100.64.9.9'])
        expect(() => listenAddress(bad, interfaces)).toThrow();
    expect(() => listenAddress(undefined, { en0: interfaces.en0 })).toThrow();
    expect(peerAllowed('100.101.102.103', '100.90.1.1')).toBe(true);
    for (const peer of ['192.168.0.20', '127.0.0.1', '8.8.8.8', undefined])
        expect(peerAllowed('100.101.102.103', peer)).toBe(false);
});

test('it waits for Tailscale saying so once, and notices it leaving', async () => {
    const utun = {
        utun4: [
            {
                family: 'IPv4' as const,
                address: '100.101.102.103',
                netmask: '',
                mac: '',
                internal: false,
                cidr: null,
            },
        ],
    };
    let reads = 0;
    const lines: string[] = [];
    const found = await waitForAddress(
        undefined,
        () => (++reads < 5 ? {} : utun),
        5,
        (l) => lines.push(l),
    );
    expect([found, reads, lines.length]).toEqual(['100.101.102.103', 5, 1]);
    let now: Parameters<typeof listenAddress>[1] = utun;
    let gone = 0;
    defer(
        watchAddress(
            found,
            () => gone++,
            () => now ?? {},
            5,
        ),
    );
    await Bun.sleep(30);
    expect(gone).toBe(0);
    now = {};
    await until(() => gone === 1);
});

test('status reads the last result of each app', () => {
    const last = lastResults(
        [
            'listening on 127.0.0.1:1',
            '2026-01-01T00:00:00Z app=alpha wrong_secret up=0 down=0',
            '2026-01-02T00:00:00Z app=alpha tunnel host=a.example up=1 down=2',
            '2026-01-02T00:00:00Z config apps.json: not valid JSON',
        ].join('\n'),
    );
    expect([...last]).toEqual([
        ['alpha', '2026-01-02T00:00:00Z tunnel host=a.example up=1 down=2'],
    ]);
});

test('a flood from one caller only pushes out its own connections', () => {
    const waiting: [string, string][] = [
        ['app', '100.90.0.1'],
        ['x1', '100.90.0.2'],
        ['x2', '100.90.0.2'],
    ];
    expect(crowded(waiting)).toBe('x1');
    expect(crowded(waiting.slice(0, 2))).toBe('app');
});

test('silence, idleness and a lookup or connect that hangs all end', async () => {
    const slow = await start({ headerMs: 100 });
    expect(await send(slow.port, 'CONNECT a:443 HT').answer).toBe('');

    const idle = await start({ idleMs: 150 });
    const call = await tunnel(idle.port);
    await until(() => call.socket.destroyed || call.socket.readableEnded);
    await until(() => idle.awake.held === 0);

    const lookup = await start({
        connectMs: 100,
        resolve: () => new Promise<string[]>(() => {}),
    });
    const ask = head('alpha', SECRET_A, `${HOST_A}:443`);
    expect(await send(lookup.port, ask).answer).toStartWith('HTTP/1.1 502');

    const dead = await start({ connectMs: 100, dial: () => new Socket() });
    expect(await send(dead.port, ask).answer).toStartWith('HTTP/1.1 502');
});

test('a refused caller that never hangs up is not kept', async () => {
    const relay = await start();
    // Bun.connect, because node:net here hangs up despite allowHalfOpen.
    const socket = await Bun.connect({
        hostname: '127.0.0.1',
        port: relay.port,
        allowHalfOpen: true,
        socket: { data() {}, end() {}, error() {} },
    });
    defer(() => socket.end());
    socket.write('CONNECT a:443 HTTP/1.1\r\n\r\n');
    await Bun.sleep(100);
    expect(
        await new Promise<number>((r) =>
            relay.server.getConnections((_, n) => r(n)),
        ),
    ).toBe(0);
});

test('tunnel lines have an hourly ceiling', async () => {
    const relay = await start();
    for (let i = 0; i < MAX_TUNNEL_LINES + 5; i++) {
        const call = await tunnel(relay.port);
        call.socket.destroy();
    }
    await Bun.sleep(50);
    expect(relay.lines).toHaveLength(MAX_TUNNEL_LINES);
}, 20_000);

test('it dials port 443, and keeps the Mac up with caffeinate', () => {
    expect(upstreamAt(PUBLIC)).toEqual({ host: PUBLIC, port: 443 });
    const ran: unknown[] = [];
    let killed = 0;
    const fake = ((command: string, args: string[]) => {
        ran.push([command, args]);
        return { on: () => {}, kill: () => killed++ };
    }) as unknown as Parameters<typeof caffeinate>[0];
    const release = caffeinate(fake, 'darwin');
    expect(ran).toEqual([
        ['/usr/bin/caffeinate', ['-i', '-w', String(process.pid)]],
    ]);
    release();
    expect(killed).toBe(1);
    caffeinate(fake, 'linux')();
    expect(ran).toHaveLength(1);
});

test('the service ends when its address leaves, and its own probe is not logged', async () => {
    const home = tempHome();
    let up = true;
    const lines: string[] = [];
    const exits: number[] = [];
    const lo = {
        family: 'IPv4' as const,
        address: '127.0.0.1',
        netmask: '',
        mac: '',
        internal: true,
        cidr: null,
    };
    const server = await serve(
        { HOME: home, ZEN_RELAY_PORT: '0', ZEN_RELAY_LISTEN: '127.0.0.1' },
        {
            read: () => (up ? { lo0: [lo] } : {}),
            everyMs: 10,
            exit: (code) => void exits.push(code),
            log: (l) => lines.push(l),
        },
    );
    defer(() => server.close());
    const port = await listening(server);
    const probe = 'CONNECT probe.invalid:443 HTTP/1.1\r\n\r\n';
    expect(await send(port, probe).answer).toStartWith('HTTP/1.1 407');
    await Bun.sleep(30);
    expect(lines.filter((l) => l.includes('app='))).toEqual([]);
    expect(exits).toEqual([]);
    up = false;
    await until(() => exits.length === 1);
    expect(exits).toEqual([1]);
});

/** A launchctl that runs the plist's program on loopback, and records calls. */
const STUB = `#!/bin/bash
state="$STUB_STATE"
echo "$*" >>"$state/calls"
alive() { [ -f "$state/pid" ] && kill -0 "$(cat "$state/pid")" 2>/dev/null; }
case "$1" in
print) alive && echo "	pid = $(cat "$state/pid")" ;;
bootout)
  [ -f "$state/stuck" ] && exit 1
  if alive; then kill "$(cat "$state/pid")"; fi
  exit 0 ;;
bootstrap)
  n=0; args=()
  while v=$(plutil -extract "ProgramArguments.$n" raw "$3" 2>/dev/null); do
    args+=("$v"); n=$((n + 1))
  done
  port=$(plutil -extract EnvironmentVariables.ZEN_RELAY_PORT raw "$3")
  ZEN_RELAY_PORT=$port ZEN_RELAY_LISTEN=127.0.0.1 nohup "\${args[@]}" \\
    >>"$(plutil -extract StandardOutPath raw "$3")" 2>&1 </dev/null &
  echo $! >"$state/pid" ;;
esac
`;

function cli(extra: Record<string, string> = {}) {
    const home = tempHome();
    const bin = join(home, 'bin');
    mkdirSync(bin);
    writeFileSync(join(bin, 'launchctl'), STUB, { mode: 0o755 });
    defer(() => {
        const pid = join(home, 'pid');
        if (!existsSync(pid)) return;
        Bun.spawnSync(['kill', readFileSync(pid, 'utf8').trim()]);
    });
    const run = (...args: string[]) => {
        const done = Bun.spawnSync(
            [process.execPath, '--no-env-file', RELAY, ...args],
            {
                cwd: home,
                env: {
                    HOME: home,
                    STUB_STATE: home,
                    ZEN_RELAY_LISTEN: '127.0.0.1',
                    PATH: `${bin}:${dirname(process.execPath)}:/usr/bin:/bin`,
                    ...extra,
                },
            },
        );
        return {
            code: done.exitCode,
            out: done.stdout.toString() + done.stderr.toString(),
        };
    };
    const calls = () =>
        existsSync(join(home, 'calls'))
            ? readFileSync(join(home, 'calls'), 'utf8')
            : '';
    return { home, run, calls, at: paths(home) };
}

const mode = (file: string) => statSync(file).mode & 0o777;

describe('the command', () => {
    test('add, new-secret and remove only look without --apply, and print no secret', () => {
        const { run, at } = cli();
        const looked = run('add', 'alpha', HOST_A);
        expect(looked.out).toContain('Looked only');
        expect(existsSync(at.config)).toBe(false);

        const added = run('add', 'alpha', HOST_A, '--apply');
        expect(added.code).toBe(0);
        const file = join(at.secrets, 'alpha');
        const secret = readFileSync(file, 'utf8').trim();
        expect(secret).toMatch(/^[0-9a-f]{64}$/);
        expect([
            mode(at.config),
            mode(at.secrets),
            mode(at.apps),
            mode(file),
        ]).toEqual([0o700, 0o700, 0o600, 0o600]);
        expect(added.out).toContain('http://alpha:<secret>@127.0.0.1:8443');

        const more = run('add', 'alpha', HOST_B, '--minutes', '10', '--apply');
        expect(readFileSync(file, 'utf8').trim()).toBe(secret);
        expect(parseApps(readFileSync(at.apps, 'utf8')).get('alpha')).toEqual({
            hosts: [HOST_A, HOST_B],
            tunnelMinutes: 10,
        });
        const listed = run('list');
        expect(listed.out).toContain(`${HOST_B}:443`);
        expect(listed.out).toContain(file);

        run('new-secret', 'alpha');
        expect(readFileSync(file, 'utf8').trim()).toBe(secret);
        const replaced = run('new-secret', 'alpha', '--apply');
        const next = readFileSync(file, 'utf8').trim();
        expect(next).not.toBe(secret);

        run('remove', 'alpha');
        expect(existsSync(file)).toBe(true);
        const removed = run('remove', 'alpha', '--apply');
        expect(existsSync(file)).toBe(false);
        expect(parseApps(readFileSync(at.apps, 'utf8')).size).toBe(0);

        for (const out of [added, more, listed, replaced, removed].map(
            (r) => r.out,
        )) {
            expect(out).not.toContain(secret);
            expect(out).not.toContain(next);
        }
    });

    test('bad input and a broken file change nothing', () => {
        const { run, at, home } = cli();
        for (const args of [
            ['add', 'alpha', '*.example.com'],
            ['add', 'alpha', '192.168.0.1'],
            ['add', 'Alpha', HOST_A],
            ['add', '../x', HOST_A],
            ['add', 'alpha'],
            ['add', 'alpha', HOST_A, '--minutes', '31'],
            ['add', 'alpha', HOST_A, '--minutes'],
            ['list', '--apply'],
            ['remove', 'nobody'],
            ['new-secret', 'nobody'],
        ])
            expect({
                args,
                code: run(...args, ...(args[0] === 'list' ? [] : ['--apply']))
                    .code,
            }).toEqual({ args, code: 1 });
        expect(existsSync(at.config)).toBe(false);
        putApps(home, '{');
        expect(run('add', 'alpha', HOST_A, '--apply').code).toBe(1);
        expect(readFileSync(at.apps, 'utf8')).toBe('{');
        // A leaked secret can still be replaced or deleted.
        putSecret(home, 'alpha', SECRET_A);
        const file = join(at.secrets, 'alpha');
        expect(run('new-secret', 'alpha', '--apply').code).toBe(0);
        expect(readFileSync(file, 'utf8')).not.toContain(SECRET_A);
        const removed = run('remove', 'alpha', '--apply');
        expect(removed.out).toContain('by hand');
        expect([removed.code, existsSync(file)]).toEqual([0, false]);
    });

    test.skipIf(process.platform === 'darwin')(
        'install is for macOS only',
        () => {
            const { run, calls } = cli();
            expect(run('install', '--apply').out).toContain('macOS only');
            expect(calls()).toBe('');
        },
    );

    test.skipIf(process.platform !== 'darwin')(
        'install and uninstall, with a stub launchctl',
        async () => {
            const { run, calls, at, home } = cli();
            const free = createServer().listen(0, '127.0.0.1');
            const port = String(await listening(free));
            await new Promise((r) => free.close(r));

            const looked = run('install', '--port', port);
            expect(looked.out).toContain('Looked only');
            expect(readdirSync(home)).toEqual(['bin']);
            expect(calls()).toBe('');

            const installed = run('install', '--port', port, '--apply');
            expect(installed.out).toContain('refused (407)');
            expect(installed.code).toBe(0);
            expect(Bun.spawnSync(['plutil', '-lint', at.unit]).success).toBe(
                true,
            );
            const unit = readFileSync(at.unit, 'utf8');
            expect(unit).toContain('local.zen.relay');
            expect(unit).not.toContain('@BUN@');
            expect(unit).not.toContain('ZEN_RELAY_LISTEN');
            expect(readFileSync(at.program, 'utf8')).toBe(
                readFileSync(RELAY, 'utf8'),
            );
            expect(calls()).toContain(
                `bootstrap gui/${process.getuid?.()} ${at.unit}`,
            );
            expect(calls()).not.toContain('com.zenhalab');

            run('add', 'alpha', HOST_A, '--apply');
            const state = run('status');
            expect(state.out).toContain('running (pid');
            expect(state.out).toContain(`127.0.0.1:${port}`);
            expect(state.out).toContain('yes (407 without a secret)');
            expect(state.out).toContain('program:  current');
            expect(state.out).toContain('alpha: no call logged');
            expect(state.out).not.toContain(
                readFileSync(join(at.secrets, 'alpha'), 'utf8').trim(),
            );
            // The port stays on a second install that does not name one.
            expect(run('install', '--apply').out).toContain(
                `127.0.0.1:${port}`,
            );
            expect(mode(at.log)).toBeDefined();

            expect(run('uninstall').out).toContain('Looked only');
            expect(existsSync(at.unit)).toBe(true);
            writeFileSync(join(home, 'stuck'), '');
            const stuck = run('uninstall', '--apply');
            expect(stuck.code).toBe(1);
            expect(stuck.out).toContain('nothing was deleted');
            expect(existsSync(at.unit)).toBe(true);
            rmSync(join(home, 'stuck'));

            expect(run('uninstall', '--apply').code).toBe(0);
            expect([at.unit, at.program].map((f) => existsSync(f))).toEqual([
                false,
                false,
            ]);
            expect(existsSync(at.apps)).toBe(true);
            expect(existsSync(join(at.secrets, 'alpha'))).toBe(true);
            expect(run('status').out).toContain('not loaded');

            expect(run('uninstall', '--purge', '--apply').code).toBe(0);
            expect([at.config, at.log].map((f) => existsSync(f))).toEqual([
                false,
                false,
            ]);
        },
        60_000,
    );
});
