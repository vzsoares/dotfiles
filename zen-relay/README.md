# zen-relay

A CONNECT relay on this Mac, for apps whose servers a site refuses: the call
goes out through the Mac, over Tailscale. It runs as the launchd user agent
`local.zen.relay` (bun, one file, no dependencies).

- Each app has its own secret and reaches only its own hosts, on port 443.
- A name that resolves to a private, loopback, link-local, Tailscale or
  on-network address is refused; the address checked is the address dialled.
- Listens on the Tailscale address only, and takes callers from the tailnet.
- Relays sealed TLS; it never reads it.
- 8 tunnels per app, 20 in all; a tunnel lasts 3 minutes, or up to 30 per app.
- Works while the Mac is awake and logged in, holds it awake while a tunnel is
  open, and waits while Tailscale is off.

## Use

Whatever changes something only looks without `--apply`.

```sh
zen-relay install --apply                    # once; needs Tailscale up
zen-relay add myapp api.example.com --apply  # prints the secret's file
zen-relay list
zen-relay status
```

The app's proxy setting is `http://myapp:<secret>@<tailscale address>:8443`,
with the secret from `~/.config/zen-relay/secrets/myapp`.

- More hosts: `add` again. Longer tunnels: `add ... --minutes 10`.
- Stop an app: `zen-relay remove myapp --apply` (open tunnels run to their end;
  to cut them too, `zen-relay install --apply` restarts the relay).
- Leaked secret: `zen-relay new-secret myapp --apply`, then `install --apply`
  to cut what is open.
- Another port: `zen-relay install --port 9443 --apply`.
- After a change to `relay.ts`: `zen-relay install --apply`.

`~/.config/zen-relay/apps.json` (mode 600) may be edited by hand; changes count
from the next call. A broken file keeps the last good one, so check `status`:

```json
{"apps": {"myapp": {"hosts": ["api.example.com"], "tunnelMinutes": 3}}}
```

## Way back

`zen-relay uninstall --apply` stops and removes the service; apps, secrets and
log stay. `--purge` deletes them too.

## What a stolen secret, or a device on the tailnet, reaches

- Without a secret: a 407, the same for any app name.
- With an app's secret: TLS to that app's hosts, from this Mac's internet
  address, and it can keep the Mac awake. The relay does not read the server
  name inside TLS, so a host on a shared CDN opens that CDN's other sites too.
- A device on the tailnet can also fill the 8 slots for connections that have
  not shown a secret yet. One flooding device pushes out its own; several
  together can block an app's new calls.
- Not checked: this home's public IPv4 address (a name pointing at the router),
  or an IPv6 network of the home outside the /48 of this Mac's own address.

## Log

`~/Library/Logs/zen-relay.log`: time, app, result (`tunnel`, `wrong_secret`,
`refused_target`, `private_address`, `not_tls`, `unreachable`, `busy`), the
allowed host and byte counts. A repeated failure at most once an hour, tunnels
at most 120 lines an hour per app; never a secret, nor anything a stranger sent.
