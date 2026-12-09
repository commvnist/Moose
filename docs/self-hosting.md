# Hosting a ComVOIP server

You need a Linux server with Docker (with Compose) and a domain name whose
DNS record points at it, with ports 80 and 443 open. Then run:

```sh
curl -fsSL https://raw.githubusercontent.com/commvnist/ComVOIP/main/deploy/install.sh | sudo sh -s chat.example.org
```

It checks that `chat.example.org` reaches this machine, starts the server
with HTTPS, and prints a link. Open the link to become the server's owner.
If something is missing (Docker, DNS, a free port), it says what and stops
before starting anything.

The link works once. Until someone opens it, running the same command again
prints a new one.

## Updating

```sh
sudo sh /opt/comvoip/install.sh --update
```

or run the `curl … | sudo sh -s -- --update` form of the command above.

## Where things live

Everything is in `/opt/comvoip`: `compose.yaml`, `Caddyfile`, and `.env`
with the generated database password (readable only by root). The data is in
Docker volumes: `comvoip_postgres` holds the server's database, and
`comvoip_caddy_data` holds its HTTPS certificates. Back up `comvoip_postgres`.
Messages in it are end-to-end encrypted: the server can't read them.
