#!/usr/bin/env bun
/**
 * zen-relay: this Mac's CONNECT relay for apps elsewhere on the tailnet
 * (README.md). One file, no dependencies: `install` copies it alone.
 *
 * Each app has its own secret and reaches only its own hosts, on port 443. It
 * relays sealed TLS and never terminates it.
 */
import { spawn, spawnSync } from 'node:child_process';
import { createHash, randomBytes, timingSafeEqual } from 'node:crypto';
import { lookup } from 'node:dns/promises';
import {
    chmodSync,
    closeSync,
    existsSync,
    fstatSync,
    mkdirSync,
    openSync,
    readFileSync,
    readSync,
    renameSync,
    rmdirSync,
    rmSync,
    statSync,
    writeFileSync,
} from 'node:fs';
import {
    BlockList,
    connect,
    createServer,
    isIP,
    type Server,
    type Socket,
} from 'node:net';
import { networkInterfaces } from 'node:os';
import { dirname, join } from 'node:path';

export const LABEL = 'local.zen.relay';
export const DEFAULT_PORT = 8443;
export const MIN_SECRET = 32;
export const DEFAULT_TUNNEL_MINUTES = 3;
export const MAX_TUNNEL_MINUTES = 30;
export const MAX_TUNNELS = 20;
export const MAX_APP_TUNNELS = 8;
/** Connections that have not shown a secret yet; see `crowded`. */
export const MAX_SILENT = 8;

const MAX_HEADER = 8 * 1024;
const HEADER_MS = 10_000;
const CONNECT_MS = 15_000;
const IDLE_MS = 180_000;
/** A stolen secret must not fill the disk with tunnel lines. */
export const MAX_TUNNEL_LINES = 120;
/** The call `status` and `install` make; from this machine it is not logged. */
const PROBE = 'CONNECT probe.invalid:443 HTTP/1.1';
/** The same failure again is counted, and written at most this often. */
const REPEAT_MS = 60 * 60_000;

const APP_NAME = /^[a-z0-9][a-z0-9-]{0,31}$/;

export function isAppName(name: string): boolean {
    return APP_NAME.test(name);
}

/** An exact DNS name: no wildcard, no address literal, no single label. */
export function isHostName(host: string): boolean {
    if (host.length > 253) return false;
    const labels = host.split('.');
    const last = labels.at(-1) ?? '';
    // A top label of letters rules out every spelling of an IP address.
    if (labels.length < 2 || !/^([a-z]{2,}|xn--[a-z0-9-]+)$/.test(last))
        return false;
    return labels.every((l) => /^[a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?$/.test(l));
}

export type AppRule = { hosts: string[]; tunnelMinutes: number };

const isRecord = (v: unknown): v is Record<string, unknown> =>
    typeof v === 'object' && v !== null && !Array.isArray(v);

/** Throws on anything unexpected: a typo must not quietly change what is allowed. */
export function parseApps(text: string): Map<string, AppRule> {
    let raw: unknown;
    try {
        raw = JSON.parse(text);
    } catch {
        throw new Error('not valid JSON');
    }
    if (!isRecord(raw) || !isRecord(raw.apps) || Object.keys(raw).length !== 1)
        throw new Error('expected {"apps": {...}} and nothing else');
    const apps = new Map<string, AppRule>();
    for (const [name, rule] of Object.entries(raw.apps)) {
        if (!isAppName(name)) throw new Error('an app name is not a-z, 0-9, -');
        if (!isRecord(rule)) throw new Error(`app ${name}: not an object`);
        const { hosts, tunnelMinutes = DEFAULT_TUNNEL_MINUTES, ...rest } = rule;
        if (Object.keys(rest).length > 0)
            throw new Error(`app ${name}: unknown setting`);
        if (
            !Array.isArray(hosts) ||
            !hosts.every(
                (h): h is string => typeof h === 'string' && isHostName(h),
            )
        )
            throw new Error(
                `app ${name}: hosts must be exact lowercase DNS names`,
            );
        if (
            typeof tunnelMinutes !== 'number' ||
            !(tunnelMinutes > 0 && tunnelMinutes <= MAX_TUNNEL_MINUTES)
        )
            throw new Error(
                `app ${name}: tunnelMinutes must be over 0, at most ${MAX_TUNNEL_MINUTES}`,
            );
        apps.set(name, { hosts, tunnelMinutes });
    }
    return apps;
}

export function paths(home = process.env.HOME ?? '') {
    if (!home.startsWith('/')) throw new Error('HOME is not set');
    const config = join(home, '.config/zen-relay');
    const share = join(home, '.local/share/zen-relay');
    return {
        config,
        apps: join(config, 'apps.json'),
        secrets: join(config, 'secrets'),
        share,
        program: join(share, 'relay.ts'),
        unit: join(home, `Library/LaunchAgents/${LABEL}.plist`),
        log: join(home, 'Library/Logs/zen-relay.log'),
    };
}

const reason = (e: unknown) => (e instanceof Error ? e.message : String(e));

const missing = (e: unknown) =>
    e instanceof Error && 'code' in e && e.code === 'ENOENT';

function readPrivate(file: string): string {
    if ((statSync(file).mode & 0o077) !== 0)
        throw new Error('must have mode 600');
    return readFileSync(file, 'utf8');
}

/** The apps in the file; none when there is no file. */
function readApps(file: string): Map<string, AppRule> {
    try {
        return parseApps(readPrivate(file));
    } catch (e) {
        if (missing(e)) return new Map();
        throw e;
    }
}

function readSecret(dir: string, app: string): string {
    if ((statSync(dir).mode & 0o077) !== 0)
        throw new Error('the secrets folder must have mode 700');
    const secret = readPrivate(join(dir, app)).trim();
    if (secret.length < MIN_SECRET)
        throw new Error(`the secret needs ${MIN_SECRET} characters or more`);
    return secret;
}

const digest = (s: string) => createHash('sha256').update(s).digest();

export type App = {
    hosts: Set<string>;
    tunnelMinutes: number;
    /** Null when its secret cannot be used: the app is then refused. */
    secret: Buffer | null;
};

/**
 * Reads the apps afresh on every call. A broken apps.json keeps the last good
 * one; secrets are never remembered, so removing or changing one counts at once.
 */
export function appStore(
    home: ReturnType<typeof paths>,
    log: (line: string) => void,
): () => Map<string, App> {
    let good = new Map<string, AppRule>();
    const told = new Map<string, string>();
    const say = (what: string, problem: string | null) => {
        if (problem === null) return void told.delete(what);
        if (told.get(what) === problem) return;
        told.set(what, problem);
        log(`${new Date().toISOString()} config ${what}: ${problem}`);
    };
    return () => {
        try {
            good = readApps(home.apps);
            say('apps.json', null);
        } catch (e) {
            say('apps.json', `${reason(e)}; keeping the last good one`);
        }
        const apps = new Map<string, App>();
        for (const [name, rule] of good) {
            let secret: Buffer | null = null;
            try {
                secret = digest(readSecret(home.secrets, name));
                say(`secret of ${name}`, null);
            } catch (e) {
                say(
                    `secret of ${name}`,
                    missing(e) ? 'there is no secret file' : reason(e),
                );
            }
            apps.set(name, {
                hosts: new Set(rule.hosts),
                tunnelMinutes: rule.tunnelMinutes,
                secret,
            });
        }
        return apps;
    };
}

type Interfaces = ReturnType<typeof networkInterfaces>;

function blockList(subnets: [string, number][], type: 'ipv4' | 'ipv6') {
    const list = new BlockList();
    for (const [net, prefix] of subnets) list.addSubnet(net, prefix, type);
    return list;
}

const SPECIAL_V4 = blockList(
    [
        ['0.0.0.0', 8],
        ['10.0.0.0', 8],
        ['100.64.0.0', 10],
        ['127.0.0.0', 8],
        ['169.254.0.0', 16],
        ['172.16.0.0', 12],
        ['192.0.0.0', 24],
        ['192.0.2.0', 24],
        ['192.88.99.0', 24],
        ['192.168.0.0', 16],
        ['198.18.0.0', 15],
        ['198.51.100.0', 24],
        ['203.0.113.0', 24],
        ['224.0.0.0', 3],
    ],
    'ipv4',
);
// Only global unicast passes, so loopback, link-local, ULA (Tailscale's too),
// mapped and NAT64 addresses need no entry of their own.
const GLOBAL_V6 = blockList([['2000::', 3]], 'ipv6');
const SPECIAL_V6 = blockList(
    [
        ['2001::', 23],
        ['2001:db8::', 32],
        ['2002::', 16],
        ['3fff::', 20],
    ],
    'ipv6',
);

/**
 * The networks this machine sits on: a home LAN may use public IPv6, and its
 * other subnets share the delegated prefix, at most a /48.
 */
function onLink(interfaces: Interfaces): BlockList {
    const list = new BlockList();
    for (const i of Object.values(interfaces).flatMap((l) => l ?? [])) {
        const type = i.family === 'IPv4' ? 'ipv4' : 'ipv6';
        let prefix = Number(i.cidr?.split('/')[1] ?? 0);
        if (type === 'ipv6' && GLOBAL_V6.check(i.address, type))
            prefix = Math.min(prefix || 48, 48);
        if (prefix >= (type === 'ipv4' ? 8 : 16))
            list.addSubnet(i.address, prefix, type);
        else list.addAddress(i.address, type);
    }
    return list;
}

export function isPublicAddress(
    address: string,
    interfaces: Interfaces = networkInterfaces(),
): boolean {
    const family = isIP(address);
    if (family === 0 || address.includes('%')) return false;
    const local = onLink(interfaces);
    if (family === 4)
        return (
            !SPECIAL_V4.check(address, 'ipv4') && !local.check(address, 'ipv4')
        );
    return (
        GLOBAL_V6.check(address, 'ipv6') &&
        !SPECIAL_V6.check(address, 'ipv6') &&
        !local.check(address, 'ipv6')
    );
}

/**
 * A Mac that dozes mid-send leaves the request half done, so it stays awake
 * while a tunnel is open (a closed lid still sleeps).
 */
export function caffeinate(
    run: typeof spawn = spawn,
    platform: string = process.platform,
): () => void {
    if (platform !== 'darwin') return () => {};
    const child = run(
        '/usr/bin/caffeinate',
        ['-i', '-w', String(process.pid)],
        { stdio: 'ignore' },
    );
    child.on('error', () => {});
    return () => void child.kill();
}

/** 100.64.0.0/10, the range Tailscale hands out. */
export function inTailnetRange(address: string): boolean {
    const [a, b] = address.split('.').map(Number);
    return a === 100 && b !== undefined && b >= 64 && b <= 127;
}

/**
 * Binding to the Tailscale address does not stop a LAN neighbour routing to it,
 * so the caller's address is checked too.
 */
export function peerAllowed(host: string, peer: string | undefined): boolean {
    if (host === '127.0.0.1') return peer === '127.0.0.1';
    return peer !== undefined && inTailnetRange(peer);
}

/** A literal address: nothing is looked up again after the check. */
export const upstreamAt = (address: string) => ({ host: address, port: 443 });

/**
 * The connection to drop: the oldest of the caller holding the most, so one
 * device flooding only pushes out its own.
 */
export function crowded<T>(waiting: Iterable<[T, string]>): T | undefined {
    const all = [...waiting];
    const held = new Map<string, number>();
    for (const [, peer] of all) held.set(peer, (held.get(peer) ?? 0) + 1);
    const most = Math.max(...held.values());
    return all.find(([, peer]) => held.get(peer) === most)?.[0];
}

export type RelayOptions = {
    host: string;
    port: number;
    apps: () => Map<string, App>;
    /** Tests only. */
    resolve?: (host: string) => Promise<string[]>;
    /** Tests only. */
    dial?: (address: string) => Socket;
    /** Tests only. */
    interfaces?: () => Interfaces;
    /** Tests only: the length of a minute of tunnel time. */
    minuteMs?: number;
    /** Tests only. */
    connectMs?: number;
    /** Tests only. */
    headerMs?: number;
    /** Tests only. */
    idleMs?: number;
    /** Holds the machine awake until the returned function is called. */
    keepAwake?: () => () => void;
    log?: (line: string) => void;
};

const systemResolve = async (host: string) =>
    (await lookup(host, { all: true, verbatim: true })).map((a) => a.address);

function within<T>(ms: number, promise: Promise<T>): Promise<T> {
    return new Promise((resolve, reject) => {
        const timer = setTimeout(() => reject(new Error('timeout')), ms);
        promise.then(resolve, reject).finally(() => clearTimeout(timer));
    });
}

export function startRelay(options: RelayOptions): Server {
    const log = options.log ?? ((line: string) => console.log(line));
    const resolve = options.resolve ?? systemResolve;
    const dial =
        options.dial ?? ((address: string) => connect(upstreamAt(address)));
    const interfaces = options.interfaces ?? networkInterfaces;
    const keepAwake = options.keepAwake ?? caffeinate;
    const connectMs = options.connectMs ?? CONNECT_MS;
    const decoy = randomBytes(32);
    const silent = new Map<Socket, string>();
    const perApp = new Map<string, number>();
    let authorised = 0;
    let tunnels = 0;
    let release = () => {};
    const seen = new Map<
        string,
        { at: number; lines: number; repeats: number }
    >();

    /** Each app and result has its hourly share of lines; the rest is counted. */
    const report = (
        app: string,
        result: string,
        host: string,
        up: number,
        down: number,
    ) => {
        const now = Date.now();
        const key = `${app} ${result}`;
        let window = seen.get(key);
        let repeats = '';
        if (!window || now - window.at >= REPEAT_MS) {
            if (window?.repeats) repeats = ` repeats=${window.repeats}`;
            window = { at: now, lines: 0, repeats: 0 };
            seen.set(key, window);
        }
        if (window.lines >= (result === 'tunnel' ? MAX_TUNNEL_LINES : 1)) {
            window.repeats += 1;
            return;
        }
        window.lines += 1;
        const to = host ? ` host=${host}` : '';
        log(
            `${new Date(now).toISOString()} app=${app} ${result}${to} up=${up} down=${down}${repeats}`,
        );
    };

    /** The first of the checked addresses that answers. */
    const open = async (
        addresses: string[],
        client: Socket,
    ): Promise<Socket | null> => {
        const until = Date.now() + connectMs;
        for (const [i, address] of addresses.entries()) {
            const left = until - Date.now();
            if (left <= 0 || client.destroyed) break;
            const socket = dial(address);
            socket.on('error', () => socket.destroy());
            const abandon = () => socket.destroy();
            client.once('close', abandon);
            const ok = await new Promise<boolean>((done) => {
                const timer = setTimeout(
                    () => socket.destroy(),
                    left / (addresses.length - i),
                );
                socket.once('connect', () => {
                    clearTimeout(timer);
                    done(true);
                });
                socket.once('close', () => {
                    clearTimeout(timer);
                    done(false);
                });
            });
            if (ok) return socket;
            client.off('close', abandon);
        }
        return null;
    };

    const server = createServer((client) => {
        client.on('error', () => client.destroy());
        if (!peerAllowed(options.host, client.remoteAddress))
            return void client.destroy();
        let head = Buffer.alloc(0);
        let upstream: Socket | null = null;
        let name = '-';
        let target = '';
        let result = 'no_request';
        let up = 0;
        let down = 0;
        let counted = false;
        let held = false;
        let cap: ReturnType<typeof setTimeout> | undefined;
        silent.set(client, client.remoteAddress ?? '');
        if (silent.size > MAX_SILENT) {
            const out = crowded(silent);
            out?.destroy();
            if (out) silent.delete(out);
        }
        const timer = setTimeout(
            () => client.destroy(),
            options.headerMs ?? HEADER_MS,
        );
        client.setTimeout(options.idleMs ?? IDLE_MS, () => client.destroy());
        client.on('close', () => {
            clearTimeout(timer);
            clearTimeout(cap);
            upstream?.destroy();
            silent.delete(client);
            if (counted) {
                authorised -= 1;
                perApp.set(name, (perApp.get(name) ?? 1) - 1);
            }
            if (held) {
                tunnels -= 1;
                if (tunnels === 0) release();
            }
            if (result !== 'probe') report(name, result, target, up, down);
        });

        const refuse = (status: string, why: string) => {
            result = why;
            // A paused socket never reads the peer's hang-up.
            client.resume();
            client.end(
                `HTTP/1.1 ${status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n`,
            );
        };

        /** After the tunnel stands, the first bytes must open a TLS handshake. */
        const relay = (first: Buffer) => {
            const forward = (chunk: Buffer) => {
                up += chunk.length;
                if (!upstream?.write(chunk)) {
                    client.pause();
                    upstream?.once('drain', () => client.resume());
                }
            };
            let sealed = false;
            let early = Buffer.alloc(0);
            const take = (chunk: Buffer) => {
                if (sealed) return forward(chunk);
                early = Buffer.concat([early, chunk]);
                if (early.length < 2) return;
                if (early[0] !== 0x16 || early[1] !== 0x03) {
                    result = 'not_tls';
                    client.destroy();
                    return;
                }
                sealed = true;
                forward(early);
            };
            client.on('data', take);
            if (first.length > 0) take(first);
        };

        const tunnel = async (host: string, rest: Buffer) => {
            let addresses: string[];
            try {
                addresses = await within(connectMs, resolve(host));
            } catch {
                addresses = [];
            }
            if (client.destroyed) return;
            const here = interfaces();
            if (addresses.some((a) => !isPublicAddress(a, here)))
                return refuse('403 Forbidden', 'private_address');
            const socket = await open(addresses, client);
            if (client.destroyed) return void socket?.destroy();
            if (!socket) return refuse('502 Bad Gateway', 'unreachable');
            upstream = socket;
            result = 'tunnel';
            held = true;
            if (tunnels === 0) release = keepAwake();
            tunnels += 1;
            socket.on('close', () => client.end());
            socket.on('data', (data: Buffer) => {
                down += data.length;
                if (!client.write(data)) {
                    socket.pause();
                    client.once('drain', () => socket.resume());
                }
            });
            client.write('HTTP/1.1 200 Connection Established\r\n\r\n');
            relay(rest);
            client.resume();
        };

        const onHead = (chunk: Buffer) => {
            head = Buffer.concat([head, chunk]);
            const end = head.indexOf('\r\n\r\n');
            if (end < 0 || end > MAX_HEADER) {
                if (head.length > MAX_HEADER) {
                    client.off('data', onHead);
                    refuse(
                        '431 Request Header Fields Too Large',
                        'bad_request',
                    );
                }
                return;
            }
            client.off('data', onHead);
            client.pause();
            clearTimeout(timer);
            const [line = '', ...headers] = head
                .subarray(0, end)
                .toString('latin1')
                .split('\r\n');
            const basic = headers
                .find((h) => /^proxy-authorization:/i.test(h))
                ?.match(/^[^:]*:\s*Basic\s+([A-Za-z0-9+/=]+)\s*$/i)?.[1];
            const pair = Buffer.from(basic ?? '', 'base64').toString('utf8');
            const colon = pair.indexOf(':');
            // The secret first: a stranger learns nothing about apps or targets.
            const app = options.apps().get(pair.slice(0, Math.max(colon, 0)));
            const right = timingSafeEqual(
                digest(pair.slice(colon + 1)),
                app?.secret ?? decoy,
            );
            // Only a name from the list ever reaches the log.
            if (app) name = pair.slice(0, colon);
            if (!app?.secret || !right)
                return refuse(
                    '407 Proxy Authentication Required',
                    line === PROBE &&
                        basic === undefined &&
                        client.remoteAddress === options.host
                        ? 'probe'
                        : 'wrong_secret',
                );
            const [method, asked = ''] = line.split(' ');
            const host = asked.toLowerCase().match(/^([a-z0-9.-]+):443$/)?.[1];
            if (method !== 'CONNECT' || !host || !app.hosts.has(host))
                return refuse('403 Forbidden', 'refused_target');
            target = host;
            const mine = perApp.get(name) ?? 0;
            if (authorised >= MAX_TUNNELS || mine >= MAX_APP_TUNNELS)
                return refuse('503 Service Unavailable', 'busy');
            silent.delete(client);
            counted = true;
            authorised += 1;
            perApp.set(name, mine + 1);
            cap = setTimeout(
                () => client.destroy(),
                app.tunnelMinutes * (options.minuteMs ?? 60_000),
            );
            result = 'abandoned';
            client.pause();
            tunnel(host, head.subarray(end + 4)).catch(() => client.destroy());
        };
        client.on('data', onHead);
    });
    server.listen(options.port, options.host);
    return server;
}

/**
 * The address to listen on: the machine's Tailscale one, or loopback when
 * asked for. Some providers use the same range, so the interface name counts.
 */
export function listenAddress(
    asked: string | undefined,
    interfaces: Interfaces = networkInterfaces(),
): string {
    if (asked === '127.0.0.1') return asked;
    const tailnet = Object.entries(interfaces)
        .filter(([name]) => /^(tailscale|utun)\d+$/.test(name))
        .flatMap(([, list]) => list ?? [])
        .filter((i) => i.family === 'IPv4' && inTailnetRange(i.address))
        .map((i) => i.address);
    const found = asked ? tailnet.find((a) => a === asked) : tailnet[0];
    if (!found)
        throw new Error(
            'no Tailscale address on this machine (is Tailscale up?)',
        );
    return found;
}

/**
 * Calls `gone` once the Tailscale address leaves the machine, or moves to
 * another interface: a socket bound to it can stay open and deaf.
 */
export function watchAddress(
    host: string,
    gone: () => void,
    read: () => Interfaces = networkInterfaces,
    everyMs = 30_000,
): () => void {
    const holder = (all: Interfaces) =>
        Object.keys(all).find((name) =>
            all[name]?.some((i) => i.address === host),
        );
    const first = holder(read());
    const timer = setInterval(() => {
        if (holder(read()) === first) return;
        clearInterval(timer);
        gone();
    }, everyMs);
    return () => clearInterval(timer);
}

/**
 * The address to listen on, once there is one. Waiting here, with one line,
 * instead of exiting keeps the service manager from restarting over and over.
 */
export async function waitForAddress(
    asked: string | undefined,
    read: () => Interfaces = networkInterfaces,
    everyMs = 30_000,
    log: (line: string) => void = console.log,
): Promise<string> {
    for (let told = false; ; told = true) {
        try {
            return listenAddress(asked, read());
        } catch (e) {
            if (!told) log(`waiting: ${reason(e)}`);
            await new Promise((r) => setTimeout(r, everyMs));
        }
    }
}

export async function serve(
    env: Record<string, string | undefined>,
    {
        read = networkInterfaces,
        everyMs = 30_000,
        exit = (code: number): void => process.exit(code),
        log = (line: string) => console.log(line),
    } = {},
): Promise<Server> {
    const port = Number(env.ZEN_RELAY_PORT ?? DEFAULT_PORT);
    const apps = appStore(paths(env.HOME), log);
    apps();
    const host = await waitForAddress(env.ZEN_RELAY_LISTEN, read, everyMs, log);
    const server = startRelay({ host, port, apps, log });
    // A failed listen (address gone) must end the process: launchd restarts it.
    server.on('error', (e) => {
        console.error(`cannot listen: ${e.message}`);
        exit(1);
    });
    server.on('listening', () => log(`listening on ${host}:${port}`));
    watchAddress(
        host,
        () => {
            log('the Tailscale address is gone');
            exit(1);
        },
        read,
        everyMs,
    );
    return server;
}

// ---- the command -----------------------------------------------------------

const USAGE = `usage: zen-relay <command>

  list                              apps, their hosts and secret files
  add <app> <host>... [--minutes N] allow an app its hosts (port 443)
  remove <app>                      forget an app and its secret
  new-secret <app>                  replace an app's secret
  status                            running, address, last result per app
  install [--port N]                install or update the service (macOS)
  uninstall [--purge]               remove it; --purge drops apps and secrets

Whatever changes something only looks without --apply.`;

class Stop extends Error {}

const out = (line = '') => console.log(line);

function privateDir(dir: string) {
    mkdirSync(dir, { recursive: true, mode: 0o700 });
    chmodSync(dir, 0o700);
}

/** Whole or not at all: the service reads these while they are written. */
function writePrivate(file: string, text: string) {
    const tmp = `${file}.tmp.${process.pid}`;
    writeFileSync(tmp, text, { mode: 0o600 });
    chmodSync(tmp, 0o600);
    renameSync(tmp, file);
}

function editableApps(file: string): Map<string, AppRule> {
    try {
        return readApps(file);
    } catch (e) {
        throw new Stop(`${file}: ${reason(e)}. Fix it first.`);
    }
}

function writeApps(file: string, apps: Map<string, AppRule>) {
    writePrivate(
        file,
        `${JSON.stringify({ apps: Object.fromEntries(apps) }, null, 2)}\n`,
    );
}

function writeSecret(dir: string, app: string) {
    privateDir(dirname(dir));
    privateDir(dir);
    writePrivate(join(dir, app), `${randomBytes(32).toString('hex')}\n`);
}

function installedPort(unit: string): number | null {
    if (!existsSync(unit)) return null;
    const found = readFileSync(unit, 'utf8').match(
        /<key>ZEN_RELAY_PORT<\/key><string>(\d+)<\/string>/,
    )?.[1];
    return found ? Number(found) : null;
}

function addressOrNull(): string | null {
    try {
        return listenAddress(process.env.ZEN_RELAY_LISTEN);
    } catch {
        return null;
    }
}

function setting(app: string, unit: string): string {
    const port = installedPort(unit) ?? DEFAULT_PORT;
    return `http://${app}:<secret>@${addressOrNull() ?? '<tailscale address>'}:${port}`;
}

function needApp(args: string[]): string {
    const app = args[0];
    if (!app || !isAppName(app))
        throw new Stop('an app name is 1 to 32 of a-z, 0-9 and -');
    return app;
}

function list() {
    const at = paths();
    const apps = editableApps(at.apps);
    if (apps.size === 0) out('no apps: every call is refused');
    for (const [name, rule] of apps) {
        let secret = join(at.secrets, name);
        try {
            readSecret(at.secrets, name);
        } catch (e) {
            secret += `  (UNUSABLE, app refused: ${missing(e) ? 'missing' : reason(e)})`;
        }
        out(`${name}  tunnel ${rule.tunnelMinutes} min`);
        for (const host of rule.hosts) out(`  host    ${host}:443`);
        out(`  secret  ${secret}`);
    }
}

const lookedOnly = () => out('Looked only. Run again with --apply.');

function add(args: string[], apply: boolean, minutes: number | undefined) {
    const at = paths();
    const app = needApp(args);
    const hosts = args.slice(1).map((h) => h.toLowerCase());
    if (hosts.length === 0) throw new Stop('name at least one host');
    const bad = hosts.find((h) => !isHostName(h));
    if (bad !== undefined)
        throw new Stop(
            `not an exact DNS name: ${bad} (no wildcard, address, port or URL)`,
        );
    if (
        minutes !== undefined &&
        !(minutes > 0 && minutes <= MAX_TUNNEL_MINUTES)
    )
        throw new Stop(`--minutes is over 0, at most ${MAX_TUNNEL_MINUTES}`);
    const apps = editableApps(at.apps);
    const old = apps.get(app);
    const rule = {
        hosts: [...new Set([...(old?.hosts ?? []), ...hosts])],
        tunnelMinutes: minutes ?? old?.tunnelMinutes ?? DEFAULT_TUNNEL_MINUTES,
    };
    // A secret left by an earlier app of this name is not handed to a new one.
    const fresh = !old || !existsSync(join(at.secrets, app));
    out(`app      ${app} (${old ? 'changed' : 'new'})`);
    for (const host of rule.hosts) out(`host     ${host}:443`);
    out(`tunnel   ${rule.tunnelMinutes} min at most`);
    out(
        `secret   ${join(at.secrets, app)} (${fresh ? 'will be made' : 'kept'})`,
    );
    out(`setting  ${setting(app, at.unit)}`);
    if (!apply) return lookedOnly();
    if (fresh) writeSecret(at.secrets, app);
    privateDir(at.config);
    apps.set(app, rule);
    writeApps(at.apps, apps);
    out('Saved. The running relay uses it from the next call.');
}

/** The apps, or why they cannot be read: a secret can be dealt with anyway. */
function appsOrProblem(file: string) {
    try {
        return { apps: readApps(file), problem: null };
    } catch (e) {
        return { apps: new Map<string, AppRule>(), problem: reason(e) };
    }
}

function remove(args: string[], apply: boolean) {
    const at = paths();
    const app = needApp(args);
    const { apps, problem } = appsOrProblem(at.apps);
    const secret = join(at.secrets, app);
    if (!apps.has(app) && !existsSync(secret))
        throw new Stop(`no app named ${app}`);
    out(`app      ${app} (will be removed)`);
    out(`secret   ${secret} (will be deleted)`);
    if (problem)
        out(`BROKEN   ${at.apps}: ${problem}. Take ${app} out of it by hand.`);
    if (!apply) return lookedOnly();
    rmSync(secret, { force: true });
    if (apps.delete(app)) writeApps(at.apps, apps);
    out('Removed. New calls are refused; open tunnels run to their end.');
}

function newSecret(args: string[], apply: boolean) {
    const at = paths();
    const app = needApp(args);
    const { apps, problem } = appsOrProblem(at.apps);
    if (!apps.has(app) && !(problem && existsSync(join(at.secrets, app))))
        throw new Stop(`no app named ${app}`);
    out(`secret   ${join(at.secrets, app)} (will be replaced)`);
    out(`setting  ${setting(app, at.unit)}`);
    if (problem) out(`BROKEN   ${at.apps}: ${problem}. Fix it too.`);
    if (!apply) return lookedOnly();
    writeSecret(at.secrets, app);
    out("Replaced. The old secret is refused; write the app's setting again.");
}

const launchctl = (...args: string[]) =>
    spawnSync('launchctl', args, { encoding: 'utf8' });

const domain = () => `gui/${process.getuid?.() ?? 0}`;

const loaded = () => launchctl('print', `${domain()}/${LABEL}`);

/** bootout returns before the agent is gone, and may fail to remove it. */
async function bootout(): Promise<boolean> {
    launchctl('bootout', `${domain()}/${LABEL}`);
    for (let i = 0; i < 40; i++) {
        if (loaded().status !== 0) return true;
        await Bun.sleep(500);
    }
    return false;
}

/** The status the relay gives a call without a secret; null when none. */
function probe(host: string, port: number): Promise<string | null> {
    return new Promise((resolve) => {
        let got = '';
        const socket = connect(port, host, () =>
            socket.write(`${PROBE}\r\n\r\n`),
        );
        const timer = setTimeout(() => socket.destroy(), 2_000);
        socket.on('data', (d) => {
            got += d;
        });
        socket.on('error', () => {});
        socket.on('close', () => {
            clearTimeout(timer);
            resolve(got.match(/^HTTP\/1\.1 (\d{3})/)?.[1] ?? null);
        });
    });
}

const xml = (s: string) =>
    s.replaceAll('&', '&amp;').replaceAll('<', '&lt;').replaceAll('>', '&gt;');

function needMac() {
    if (process.platform !== 'darwin') throw new Stop('macOS only');
}

async function install(apply: boolean, asked: number | undefined) {
    needMac();
    const at = paths();
    const template = join(import.meta.dir, '../launchd/zen-relay.plist');
    if (!existsSync(template))
        throw new Stop('run install from the dotfiles checkout');
    const port = asked ?? installedPort(at.unit) ?? DEFAULT_PORT;
    if (!Number.isInteger(port) || port < 1024 || port > 65535)
        throw new Stop('--port is 1024 to 65535');
    const bun = Bun.which('bun') ?? process.execPath;
    const address = addressOrNull();
    if (!address)
        throw new Stop(
            'no Tailscale address on this machine (is Tailscale up?)',
        );
    const apps = editableApps(at.apps);
    out(`bun:         ${bun}`);
    out(`listens on:  ${address}:${port} (Tailscale only)`);
    out(`program:     ${at.program}`);
    out(`apps:        ${at.apps} (${apps.size} apps)`);
    out(`secrets:     ${at.secrets}`);
    out(
        `start file:  ${at.unit} (${existsSync(at.unit) ? 'replaced' : 'new'})`,
    );
    out(`log:         ${at.log}`);
    if (!apply) return lookedOnly();

    privateDir(at.config);
    privateDir(at.secrets);
    if (!existsSync(at.apps)) writeApps(at.apps, apps);
    mkdirSync(at.share, { recursive: true });
    mkdirSync(dirname(at.unit), { recursive: true });
    mkdirSync(dirname(at.log), { recursive: true });
    writeFileSync(at.program, readFileSync(import.meta.path));
    const values: Record<string, string> = {
        BUN: bun,
        PROGRAM: at.program,
        DIR: at.share,
        PORT: String(port),
        LOG: at.log,
    };
    writeFileSync(
        at.unit,
        readFileSync(template, 'utf8').replace(/@([A-Z]+)@/g, (all, key) =>
            xml(values[key] ?? all),
        ),
    );
    if (!(await bootout()))
        throw new Stop(
            `the old agent is still loaded. Try: launchctl bootout ${domain()}/${LABEL}`,
        );
    if (launchctl('bootstrap', domain(), at.unit).status !== 0)
        throw new Stop('launchctl bootstrap failed');
    let code: string | null = null;
    for (let i = 0; i < 20 && code !== '407'; i++) {
        await Bun.sleep(500);
        code = await probe(address, port);
    }
    if (code !== '407')
        throw new Stop(
            `the relay did not answer (got ${code ?? 'nothing'}, expected 407). Read ${at.log}.`,
        );
    out('Running: a call without a secret is refused (407).');
}

async function uninstall(apply: boolean, purge: boolean) {
    needMac();
    const at = paths();
    const own = [at.unit, at.program];
    if (purge) {
        const secrets = existsSync(at.secrets)
            ? [...new Bun.Glob('*').scanSync({ cwd: at.secrets, dot: true })]
            : [];
        own.push(at.log, at.apps, ...secrets.map((s) => join(at.secrets, s)));
    }
    for (const file of own)
        out(`${file}: ${existsSync(file) ? 'will be deleted' : 'absent'}`);
    if (!purge) out(`kept: ${at.apps}, ${at.secrets}, ${at.log}`);
    if (!apply) return lookedOnly();
    if (!(await bootout()))
        throw new Stop(
            `the agent is still loaded; nothing was deleted. Try: launchctl bootout ${domain()}/${LABEL}`,
        );
    for (const file of own) rmSync(file, { force: true });
    for (const dir of purge ? [at.share, at.secrets, at.config] : [at.share]) {
        try {
            rmdirSync(dir);
        } catch {
            // Absent, or it holds something that is not ours.
        }
    }
    out('Removed.');
}

/** The end of the log: it only grows. */
function tail(file: string, bytes = 256 * 1024): string {
    if (!existsSync(file)) return '';
    const fd = openSync(file, 'r');
    try {
        const size = fstatSync(fd).size;
        const buffer = Buffer.alloc(Math.min(size, bytes));
        readSync(fd, buffer, 0, buffer.length, size - buffer.length);
        return buffer.toString('utf8');
    } finally {
        closeSync(fd);
    }
}

export function lastResults(log: string): Map<string, string> {
    const last = new Map<string, string>();
    for (const line of log.split('\n')) {
        const found = line.match(/^(\S+) app=(\S+) (.*)$/);
        if (found) last.set(found[2] ?? '', `${found[1]} ${found[3]}`);
    }
    return last;
}

async function status() {
    const at = paths();
    const port = installedPort(at.unit);
    const address = addressOrNull();
    if (process.platform === 'darwin') {
        const job = loaded();
        const pid = job.stdout?.match(/^\s*pid = (\d+)/m)?.[1];
        out(
            `service:  ${job.status !== 0 ? 'not loaded' : pid ? `running (pid ${pid})` : 'loaded, not running'}`,
        );
    } else out('service:  macOS only');
    out(
        `address:  ${address ? `${address}:${port ?? DEFAULT_PORT}` : 'no Tailscale address (the relay waits for one)'}`,
    );
    if (address && port !== null)
        out(
            `answers:  ${(await probe(address, port)) === '407' ? 'yes (407 without a secret)' : 'NO'}`,
        );
    const same =
        existsSync(at.program) &&
        readFileSync(at.program).equals(readFileSync(import.meta.path));
    out(
        `program:  ${!existsSync(at.program) ? 'not installed' : same ? 'current' : 'differs from the checkout (zen-relay install --apply)'}`,
    );
    let apps: Map<string, AppRule>;
    try {
        apps = readApps(at.apps);
    } catch (e) {
        out(`apps:     ${at.apps} BROKEN: ${reason(e)}`);
        apps = new Map();
    }
    const last = lastResults(tail(at.log));
    for (const name of apps.keys())
        out(`  ${name}: ${last.get(name) ?? 'no call logged'}`);
    const stranger = last.get('-');
    if (stranger) out(`  (no known app): ${stranger}`);
    out('A repeated failure is logged at most once an hour.');
}

export async function main(argv: string[]) {
    const flags = new Map<string, string>();
    const args: string[] = [];
    for (let i = 0; i < argv.length; i++) {
        const a = argv[i] ?? '';
        if (a === '--minutes' || a === '--port') flags.set(a, argv[++i] ?? '');
        else if (a.startsWith('--')) flags.set(a, '');
        else args.push(a);
    }
    const [command, ...rest] = args;
    const allowed: Record<string, string[]> = {
        add: ['--apply', '--minutes'],
        remove: ['--apply'],
        'new-secret': ['--apply'],
        install: ['--apply', '--port'],
        uninstall: ['--apply', '--purge'],
    };
    const unknown = [...flags.keys()].find(
        (f) => !(allowed[command ?? ''] ?? []).includes(f),
    );
    const help = flags.has('--help') || command === 'help' || !command;
    if (help) return out(USAGE);
    if (unknown) throw new Stop(`unknown option ${unknown}\n${USAGE}`);
    const apply = flags.has('--apply');
    const number = (flag: string) =>
        flags.has(flag) ? Number(flags.get(flag) || Number.NaN) : undefined;
    switch (command) {
        case 'serve':
            await serve(process.env);
            return;
        case 'list':
            return list();
        case 'add':
            return add(rest, apply, number('--minutes'));
        case 'remove':
            return remove(rest, apply);
        case 'new-secret':
            return newSecret(rest, apply);
        case 'status':
            return status();
        case 'install':
            return install(apply, number('--port'));
        case 'uninstall':
            return uninstall(apply, flags.has('--purge'));
        default:
            throw new Stop(`unknown command ${command}\n${USAGE}`);
    }
}

if (import.meta.main) {
    try {
        await main(process.argv.slice(2));
    } catch (e) {
        console.error(`STOP: ${reason(e)}`);
        process.exit(e instanceof Stop ? 1 : 2);
    }
}
